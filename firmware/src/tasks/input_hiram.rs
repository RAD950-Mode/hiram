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
    RTCW_KEYER_CFG, RTCW_KEY_DOWN, RTCW_MACRO_BUF, RTCW_MACRO_BUSY, RTCW_MACRO_LEN, RTCW_MACRO_SEQ,
    RTCW_SIDETONE_ON, RTCW_TX_ECHO, RTCW_TX_HOLD, RTCW_TX_READY, SCREEN_DARK,
};
use crate::hal::gpio::Mode;
use core::sync::atomic::Ordering::{Acquire, Relaxed};
use embassy_time::{Duration, Instant, Timer};
use ferrite_core::acc::AccDet;
use ferrite_core::msg::RadioCmd;
use ferrite_core::keys::{CODE_PTT_A, CODE_PTT_B, CODE_PTT_VFO, DIRECT, GROUND_ROW, ROWS};
use ferrite_core::urtcw::{IambicKeyer, KeyerConfig, KeyerMode, PaddleInput, PaddleSource};
use keypad::{Encoder, Keys, Matrix};

/// Single-threaded real-time CW iambic keyer + state owned solely by `input::task()` (`PRIO_INPUT = 5`).
/// Stored in static RAM so `input::task()` stack stays minimal.
static mut RT_CW_KEYER: IambicKeyer = IambicKeyer::new(KeyerConfig::default_const());
static mut RT_CW_STATE: CwKeyerRt = CwKeyerRt::new();

struct CwKeyerRt {
    was_active: bool,
    tone_on: bool,
    tone_pitch: u16,
    tone_vol: u8,
    waiting_tx_ms: u16,
    /// Packed first/second/inject pending paddle codes (`2 bits` each: `0=none, 1=dit, 2=dah`).
    pending: u8,
    /// Packed symmetric external paddle release-debounce state (`bit0=dit_on, bits1..3=dit_off, bit4=dah_on, bits5..7=dah_off`).
    ext_deb: u8,
    last_macro_seq: u16,
    /// Off-the-shelf pogo→K1 paddle Dah detect (`bit0=k1_armed, bit1=k1_dah, bit2=pc10_idle_hi, bit3=use_pc10, bits4..7=hi_cnt`):
    /// arms once `PC15` rests LOW ≥ 20 ms (K1 adapter seated); auto-promotes to direct 15 us `PC10`
    /// (`UART4 TX` / K1 `lr` mic-bias) polling when `PC10` rests HIGH at idle and drops LOW on Dah
    /// (bypassing `PC15`'s ~100 ms hardware RC debounce tail completely!), with `PC15` fallback.
    k1_flags: u8,
    k1_low_ms: u16,
    k1_high_ms: u16,
}

impl CwKeyerRt {
    const fn new() -> Self {
        Self {
            was_active: false,
            tone_on: false,
            tone_pitch: 700,
            tone_vol: 0,
            waiting_tx_ms: 0,
            pending: 0,
            ext_deb: 0,
            last_macro_seq: 0,
            k1_flags: 0,
            k1_low_ms: 0,
            k1_high_ms: 0,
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
    let mut cw_was = false;
    let mut next = Instant::now();
    loop {
        let cw_active = RTCW_KEYER_ACTIVE.load(Relaxed);
        if cw_active || cw_was {
            cw_was = cw_active;
            if let Some((want_tone, pitch_hz, vol)) = cw_keyer_tick(cw_active) {
                cw_update_tone(want_tone, pitch_hz, vol);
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
    critical_section::with(|_| {
        let len = (RTCW_MACRO_LEN.load(Relaxed) as usize).min(48);
        if len == 0 {
            keyer.abort_macro();
            rt.waiting_tx_ms = 0;
            rt.pending = 0;
        } else {
            // SAFETY: protected by `critical_section` against UI writes.
            let buf = unsafe { &*core::ptr::addr_of!(RTCW_MACRO_BUF) };
            keyer.send_text(&buf[..len]);
        }
    });
}

#[inline(never)]
fn cw_update_tone(want_tone: bool, pitch_hz: u16, sidetone_vol: u8) {
    // SAFETY: accessed solely from single-threaded `input::task()`.
    let rt = unsafe { &mut *core::ptr::addr_of_mut!(RT_CW_STATE) };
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
    const K1_ARMED: u8 = 1 << 0;
    const K1_DAH: u8 = 1 << 1;
    const K1_PC10_OK: u8 = 1 << 2;
    const K1_USE_PC10: u8 = 1 << 3;

    let btn_dit = !KEY_DIRECT0.read();
    let btn_dah = !KEY_DIRECT1.read();
    let raw_acc_dit = !KEY_SIDE2.read();
    let mut pc10_low = false;
    if paddle_src == PaddleSource::AccPort && !cat_usb {
        if !ACC_DET.read() {
            rt.k1_high_ms = 0;
            rt.k1_low_ms = rt.k1_low_ms.saturating_add(1);
            if rt.k1_low_ms >= 20 {
                rt.k1_flags |= K1_ARMED;
            }
            rt.k1_flags &= !K1_DAH;
        } else {
            rt.k1_low_ms = 0;
            if (rt.k1_flags & K1_ARMED) != 0 {
                rt.k1_high_ms = rt.k1_high_ms.saturating_add(1);
                if rt.k1_high_ms >= 3000 {
                    rt.k1_flags = 0;
                } else {
                    rt.k1_flags |= K1_DAH;
                }
            } else {
                rt.k1_flags &= !K1_DAH;
            }
        }
        // Direct fast-digital K1 Dah probe on `PC10` (pogo pin 11 / K1 `lr` mic-bias, 230400-baud pin
        // with zero 100 ms RC filter): briefly sample `InPu` for 15 us and immediately restore `OutPp` HIGH
        // so `PC15` stays armed and `lr` stays pre-charged. Never touch `PC10` during an active USB link session.
        if (rt.k1_flags & K1_ARMED) != 0 && !crate::chan::LINK_SESSION.load(Relaxed) {
            let pc10 = crate::hal::gpio::pin(crate::hal::gpio::GPIOC, 10);
            pc10.config(Mode::InPu);
            crate::hal::time::delay_us(15);
            pc10_low = !pc10.read();
            pc10.output(true, Mode::OutPp);

            let mut hi_cnt = rt.k1_flags >> 4;
            if (rt.k1_flags & K1_DAH) == 0 {
                if !pc10_low {
                    hi_cnt = hi_cnt.saturating_add(1).min(15);
                    if hi_cnt >= 10 {
                        rt.k1_flags |= K1_PC10_OK;
                    }
                } else if (rt.k1_flags & K1_USE_PC10) == 0 {
                    // `PC10` reads low even while `PC15` is idle -> external load pulls `PC10` low; stay on `PC15`.
                    hi_cnt = 0;
                    rt.k1_flags &= !K1_PC10_OK;
                }
            }
            rt.k1_flags = (rt.k1_flags & 0x0F) | (hi_cnt << 4);
            if (rt.k1_flags & K1_PC10_OK) != 0 && pc10_low && !raw_acc_dit {
                rt.k1_flags |= K1_USE_PC10;
            }
        }
    } else {
        rt.k1_flags = 0;
        rt.k1_low_ms = 0;
        rt.k1_high_ms = 0;
    }
    let raw_acc_dah = if paddle_src == PaddleSource::AccPort && !cat_usb {
        if (rt.k1_flags & K1_USE_PC10) != 0 {
            pc10_low
        } else if (rt.k1_flags & K1_ARMED) != 0 {
            (rt.k1_flags & K1_DAH) != 0
        } else {
            !crate::hal::gpio::pin(crate::hal::gpio::GPIOC, 11).read()
        }
    } else {
        false
    };
    let deb = |state: &mut u8, shift: u8, raw: bool| -> bool {
        let on = (*state >> shift) & 1 != 0;
        let off = (*state >> (shift + 1)) & 7;
        let (new_on, new_off) = if raw {
            (true, 0u8)
        } else if on {
            let n = off.saturating_add(1);
            // 0 ms press latency, 5 ms release holdoff absorbs mechanical & PC15 RC release bounce
            if n >= 5 { (false, 0) } else { (true, n) }
        } else {
            (false, 0)
        };
        *state = (*state & !(0x0F << shift)) | ((new_on as u8) << shift) | ((new_off & 7) << (shift + 1));
        new_on
    };
    let acc_dit = deb(&mut rt.ext_deb, 0, raw_acc_dit);
    let acc_dah = deb(&mut rt.ext_deb, 4, raw_acc_dah);
    let bt = RTCW_BT_PADDLES.load(Relaxed);
    let bt_dit = (bt & 1) != 0;
    let bt_dah = (bt & 2) != 0;
    let ser_dit = (bt & 4) != 0;
    let ser_dah = (bt & 8) != 0;
    let ext_dit = if paddle_src == PaddleSource::Serial { ser_dit } else { acc_dit };
    let ext_dah = if paddle_src == PaddleSource::Serial { ser_dah } else { acc_dah };
    match paddle_src {
        PaddleSource::Auto => PaddleInput {
            dit: btn_dit || ext_dit || bt_dit,
            dah: btn_dah || ext_dah || bt_dah,
        },
        PaddleSource::SideButtons => PaddleInput { dit: btn_dit, dah: btn_dah },
        PaddleSource::AccPort => PaddleInput { dit: ext_dit, dah: ext_dah },
        PaddleSource::Serial => PaddleInput {
            dit: ext_dit || bt_dit,
            dah: ext_dah || bt_dah,
        },
    }
}

/// Real-time 1 ms CW keyer & `DAC1` sidetone engine running at `PRIO_INPUT = 5` (above DSP, Radio, and UI).
/// Immune to LCD SPI draws and 52-channel FFT Skimmer CPU load; holds off element #1 until `RTCW_TX_READY`
/// confirms the TX relay, BK4829, and speaker amp have settled so the first dit is never clipped.
#[inline(never)]
fn cw_keyer_tick(active: bool) -> Option<(bool, u16, u8)> {
    // SAFETY: `RT_CW_KEYER` and `RT_CW_STATE` are accessed exclusively from the single-threaded `input::task()`.
    let keyer = unsafe { &mut *core::ptr::addr_of_mut!(RT_CW_KEYER) };
    let rt = unsafe { &mut *core::ptr::addr_of_mut!(RT_CW_STATE) };
    if !active {
        if rt.was_active {
            rt.was_active = false;
            keyer.reset();
            rt.waiting_tx_ms = 0;
            rt.pending = 0;
            rt.ext_deb = 0;
            rt.k1_flags = 0;
            rt.k1_low_ms = 0;
            rt.k1_high_ms = 0;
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
        rt.waiting_tx_ms = 0;
        rt.pending = 0;
        rt.ext_deb = 0;
        rt.last_macro_seq = RTCW_MACRO_SEQ.load(Acquire);
    }

    // Unpack live keyer config pushed atomically from UI task.
    let cfg = RTCW_KEYER_CFG.load(Relaxed);
    let wpm = ((cfg & 0xFF) as u8).clamp(5, 45);
    let mode = match (cfg >> 8) & 0x0F {
        0 => KeyerMode::Straight,
        1 => KeyerMode::IambicA,
        2 => KeyerMode::IambicB,
        3 => KeyerMode::Ultimatic,
        _ => KeyerMode::Bug,
    };
    let practice = ((cfg >> 12) & 1) != 0;
    let reverse = ((cfg >> 13) & 1) != 0;
    let paddle_src = match (cfg >> 14) & 0x03 {
        0 => PaddleSource::Auto,
        1 => PaddleSource::SideButtons,
        2 => PaddleSource::AccPort,
        _ => PaddleSource::Serial,
    };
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
        rt.pending = 0;
        rt.waiting_tx_ms = 0;
        RTCW_KEY_DOWN.store(false, Relaxed);
        RTCW_TX_HOLD.store(false, Relaxed);
        RTCW_SIDETONE_ON.store(false, Relaxed);
        RTCW_MACRO_BUSY.store(false, Relaxed);
        if !paddle.dit && !paddle.dah {
            crate::chan::RTCW_TX_INHIBIT.store(false, core::sync::atomic::Ordering::Release);
        }
        return Some((false, pitch_hz, sidetone_vol));
    }
    if live_tx && !tx_ready {
        let first = rt.pending & 3;
        let second = (rt.pending >> 2) & 3;
        let want_start = paddle.dit || paddle.dah || first != 0 || keyer.is_sending_or_queued();
        if want_start {
            RTCW_TX_HOLD.store(true, Relaxed);
            if rt.waiting_tx_ms == 0 {
                // Wake UI task immediately so `RtcwTx { on: true }` dispatches without waiting for next poll.
                let _ = INPUT.try_send(Input::Knob(0));
            }
            if first == 0 {
                if paddle.dit {
                    rt.pending = (rt.pending & !3) | 1;
                } else if paddle.dah {
                    rt.pending = (rt.pending & !3) | 2;
                }
            } else if second == 0 {
                if first == 1 && paddle.dah {
                    rt.pending = (rt.pending & !0x0C) | (2 << 2);
                } else if first == 2 && paddle.dit {
                    rt.pending = (rt.pending & !0x0C) | (1 << 2);
                }
            }
            rt.waiting_tx_ms = rt.waiting_tx_ms.saturating_add(1);
            if rt.waiting_tx_ms >= 150 {
                // TX refused or blocked (e.g. band/battery guard): release cleanly instead of wedging.
                keyer.abort_macro();
                rt.waiting_tx_ms = 0;
                rt.pending = 0;
                RTCW_TX_HOLD.store(false, Relaxed);
            }
            RTCW_KEY_DOWN.store(false, Relaxed);
            RTCW_SIDETONE_ON.store(false, Relaxed);
            RTCW_MACRO_BUSY.store(keyer.macro_active(), Relaxed);
            return Some((false, pitch_hz, sidetone_vol));
        }
        rt.waiting_tx_ms = 0;
        rt.pending = 0;
    }

    let first = rt.pending & 3;
    let second = (rt.pending >> 2) & 3;
    let inject = (rt.pending >> 4) & 3;
    let eff_paddle = if first != 0 {
        rt.pending = second << 4;
        PaddleInput { dit: first == 1, dah: first == 2 }
    } else if inject != 0 {
        rt.pending = 0;
        PaddleInput {
            dit: paddle.dit || inject == 1,
            dah: paddle.dah || inject == 2,
        }
    } else {
        paddle
    };
    rt.waiting_tx_ms = 0;

    let out = keyer.tick_1ms(eff_paddle);
    if let Some(ch) = out.echoed_char {
        RTCW_TX_ECHO.store(ch, Relaxed);
    }

    RTCW_KEY_DOWN.store(out.rf_key_down, Relaxed);
    RTCW_TX_HOLD.store(out.tx_hold, Relaxed);
    RTCW_SIDETONE_ON.store(out.sidetone_on, Relaxed);
    RTCW_MACRO_BUSY.store(keyer.macro_active(), Relaxed);

    let want_tone = out.sidetone_on && sidetone_vol > 0;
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
