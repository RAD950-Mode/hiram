//! RM-08 board: every pin the firmware uses, the safe state and start-up. Source: stock V0.14's GPIO init
//! (0x08016EE8) and every use of its pins, `~/Code/rm08/analysis/pinmap.md`. (L) = role is likely, not yet
//! confirmed on a radio; nothing here has run on one yet.
//!
//! The same names as the RT-950's board (`rt950.rs`), so the HAL, `bus.rs` and the tasks don't know which radio they
//! run on. Differences that matter for safety:
//! - **PE6 is the RM-08's transmit enable** (an output, high for a whole transmission), where the RT-950 reads a
//!   PTT on it. The safe state drives it low with the RF paths.
//! - PE2 and PE3 are PTT A and B the other way round from the RT-950 (stock's code; to check on the jack).
//! - The power hold is PC15 (PA11 is USB D- on the RM-08); there is no keypad matrix, no band relay, no keypad light.
//! - PB2 is a third receive path (stock's band 2), PE4 / PE9 switch local and Bluetooth audio.
use crate::hal::gpio::{pin, Mode, Pin, GPIOA, GPIOB, GPIOC, GPIOD, GPIOE};
use crate::hal::{clock, gpio, sys, time, tone};
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use ferrite_core::audioout::rm08_speaker;

// HW.md rule 2 (no transmit until measured) lifted Dec 15, 2026 at Alex's request: the transmit build transmits.
// First key-ups into a dummy load with a meter, Low power first (the RT-950's TX bench rules).
/// Pins never driven high (`hal::gpio::Pin::set`): none since Dec 15, 2026 (the full transmit build, Alex's call).
/// They were the transmit enable PE6 and the TX path selects PB1 (VHF), PE7 (UHF), PE14 (HF / CB).
#[cfg(not(feature = "screen-test"))]
pub const DRY_LOW: [Pin; 0] = [];
/// The screen test build (`screen-test`): they are held low again, and the model says dry only.
#[cfg(feature = "screen-test")]
pub const DRY_LOW: [Pin; 4] = [TX_EN, pin(GPIOB, 1), pin(GPIOE, 7), pin(GPIOE, 14)];
const _: () = assert!(ferrite_core::model::DRY_ONLY != DRY_LOW.is_empty(), "dry only by the model and by the pins, or by neither");

// RF: active-high path selects, plus the PA drive (DAC2 output, held at 0 V as a GPIO) and the transmit enable.
// Stock's rf_path (0x0801E0A4): band 0 PB0 / PB1, 1 and 3 PE12 / PE7, 2 PB2 / PB1, 4 (HF / CB) PE13 / PE14.
pub static RF_PINS: [Pin; 9] = [
    pin(GPIOB, 0),  // VHF RX
    pin(GPIOB, 1),  // VHF TX
    pin(GPIOE, 12), // UHF RX
    pin(GPIOE, 7),  // UHF TX
    pin(GPIOE, 13), // HF / CB RX
    pin(GPIOE, 14), // HF / CB TX
    pin(GPIOA, 5),  // PA drive (L)
    pin(GPIOB, 2),  // the third receive path (stock's band 2)
    TX_EN,
];
/// PE6: high from the start of a transmission to its end (stock 0x0802595E / 0x08025B44). Low in the safe state and
/// raised with the TX select (`tasks::radio::hw`).
pub const TX_EN: Pin = pin(GPIOE, 6); // (L)

/// The transmit enable PE6 with the TX select (the Radio task's path machine, `tasks::radio::hw`): high from a
/// transmission's start to its end, as stock raises it at key-up (0x0802595E).
#[inline(always)]
pub fn tx_enable(on: bool) {
    TX_EN.write(on);
}
/// The RT-950's band relay (PC4, chip 1's HF path): the RM-08 has none, its HF / CB path (PE13 / PE14) is switched by
/// the selects alone (stock's rf_path drives no other pin for band 4). The path machine's relay steps land here and
/// move nothing; the state is kept so its log reads what was asked. (PC4 is a front key on the RM-08: never driven.)
pub const RELAY: NoPin = NoPin(&RELAY_STATE);
static RELAY_STATE: AtomicBool = AtomicBool::new(false);
pub static BK_CS: [Pin; 2] = [pin(GPIOE, 8), pin(GPIOE, 15)]; // BK4829 #0, #1
pub const BK_SCK: Pin = pin(GPIOE, 10);
pub const BK_SDA: Pin = pin(GPIOE, 11);

// Audio
/// PB8 the amplifier (high = on); PE4 the local audio path (high in receive, low in transmit and with Bluetooth
/// audio). Both (L).
pub static AMP_EN: [Pin; 2] = [pin(GPIOB, 8), pin(GPIOE, 4)];
/// PE1: speaker mute, high = muted. Stock's audio arbiter (0x08023A50) clears it with PB8 set whenever any audio
/// source is open, and sets it with PB8 cleared when none is (C for the code; "mute" is L). Muted in the safe state;
/// [`speaker`] moves it with PB8.
pub const SPK_MUTE: Pin = pin(GPIOE, 1);
/// The shared code's name for the RT-950's speaker-mic route (its PE1). The RM-08 has no accessory detect, so the
/// Radio task's accessory steps never come (only the RT-950's input task sends them) and, in the transmit build that
/// the RM-08 doesn't have, its PTT routing; the bench's `pin` (TERM-46) drives the RM-08's PE1, the mute, by this name.
/// A stray accessory step would set it high: muted, the safe side.
pub const ACC_ROUTE: Pin = SPK_MUTE;
/// PB3: an audio gate stock's arbiter raises for its audio sources 0 and 2 (2 is the receiver's: opened at 0x0801E7FE,
/// 0x0801E88C with squelch) and lowers when they close (0x08023B10-0x08023B56) (C for the code; what it gates is L).
/// Raised with the speaker ([`speaker`]). The RT-950's keypad light pin: here never PWM (`HAS_KEYPAD_LIGHT`).
pub const AUDIO_GATE: Pin = pin(GPIOB, 3);
/// PE9: Bluetooth audio path, high while Bluetooth audio is connected (L). Low: Bluetooth is off.
pub const BT_AUDIO: Pin = pin(GPIOE, 9);
/// PA15: stock sets it high once at start and never again (role unknown). The shared code's crossband audio select
/// (the RT-950's PA15), which the crossband repeater lowers. Whether it routes anything here isn't known: stock RM-08
/// has no crossband repeater.
pub const REPEAT_AUDIO: Pin = pin(GPIOA, 15);
/// PC12, DAC1's mic-line switch (owned by the audio HAL), for the bench's `pin` (TERM-46), as on the RT-950.
#[cfg(feature = "bench")]
pub const MIC_INJECT: Pin = crate::hal::audio::MIC_INJECT;
/// PC9: stock raises it only while Bluetooth audio is connected; for the bench's `pin` (TERM-46).
#[cfg(feature = "bench")]
pub const PC9_AUDIO: Pin = pin(GPIOC, 9);

// Power
/// PC15: the power hold latch, set at start-up, cleared to switch off (stock 0x0800CA20, 0x08010E4A) (C).
pub const HOLD: Pin = pin(GPIOC, 15);
/// PE0: the power/volume knob's push switch, low = pressed (a momentary switch, where the RT-950's PE0 is an on/off
/// switch). Holding it is what powers the radio until [`HOLD`] is set.
pub const KNOB_SW: Pin = pin(GPIOE, 0);
/// The shared code's power switch ([`PowerSw`]): "off" once the knob has been held for the power-off.
pub const POWER_SW: PowerSw = PowerSw;
/// The shared code's power hold ([`PowerHold`]): released only once the knob is let go, as stock does.
pub const POWER_HOLD: PowerHold = PowerHold;

// SPI flash on SPI2 (PB13 SCK, PB14 MISO, PB15 MOSI). Writes only inside ferrite_core::layout::WRITABLE.
pub const FLASH_CS: Pin = pin(GPIOB, 12);

// Broadcast receiver SI4732 (the same chip and patch as the RT-950's): bit-banged I2C, 7-bit address 0x11
pub const SI_SCL: Pin = pin(GPIOB, 6);
pub const SI_SDA: Pin = pin(GPIOB, 7);
pub const SI4732_ADDR: u8 = 0x11;
pub const SI_RST: Pin = pin(GPIOA, 6);
/// PA7: the broadcast receiver's input (the HF ANT jack or the other input, stock's setting byte +0x43). The RM-08
/// has no second select line (PC5 has no use in stock); both entries are PA7 so the shared code drives one pin.
pub const SI_IN: [Pin; 2] = [pin(GPIOA, 7), pin(GPIOA, 7)];

// GPS on USART3 (PB10 TX, PB11 RX); Bluetooth module on USART1 (PA9 TX, PA10 RX)
pub const GPS_PWR_N: Pin = pin(GPIOA, 8); // low = GPS powered
pub const BT_PWR: Pin = pin(GPIOB, 9); // (L) high = module powered
/// PA3: the Bluetooth module's control line, high while Bluetooth is on (L).
pub const BT_CTL: Pin = pin(GPIOA, 3);

// Display: ST7789-family, 8080 8-bit, data on PD8-PD15, as the RT-950's; landscape (MADCTL 0x60, `MODEL`).
pub const LCD_WR: Pin = pin(GPIOD, 0);
pub const LCD_CS: Pin = pin(GPIOD, 1);
pub const LCD_RST: Pin = pin(GPIOD, 2);
pub const LCD_DC: Pin = pin(GPIOD, 3);
pub const LCD_DATA_PORT: u32 = GPIOD;

// Indicators
pub const LED_RED: Pin = pin(GPIOC, 13); // (L) TX / band B
pub const LED_GREEN: Pin = pin(GPIOC, 14); // (L) RX / band A
pub const SCREEN_LIGHT: Pin = pin(GPIOC, 6); // the only backlight pin (stock 0x08018614)
pub const LED_ACTIVE_HIGH: bool = true; // (L)
/// No keypad light: `hal::backlight` leaves TMR2, its remap and PB3 ([`AUDIO_GATE`]) alone.
pub const HAS_KEYPAD_LIGHT: bool = false;
/// No programming cable: UART4 is the mic's line ([`MIC_RX`]). No link, terminal or cable log on it, and nothing is
/// ever sent on it (HW.md rule 4): the fault report isn't printed, the RM-08's link task leaves UART4 alone.
/// SAFE-8's watchdog: OFF while the RM-08 port is developed, ON for the final check (the user, Dec 7, 2026).
/// Off, Ferrite's 'U' jumps straight into the bootloader with no reset (`rm08_boot::jump_into_bootloader`), so the
/// bench needs no key combination; nothing but a reset stops the watchdog once it runs, and a reset switches the
/// RM-08 off (PC15). `tools/mkbinx.sh` says so on every RM-08 build while it is off.
pub const WATCHDOG: bool = false;
pub const CABLE: bool = false;
/// The cable log (TERM-28, bench builds) has a port all the same: USB's console pipe, which is the RM-08's cable
/// (`tasks::link`). A fault's report still goes nowhere (it writes the UART straight, and UART4 is the mic's).
pub const CABLE_LOG: bool = true;
/// The link's interrupt: USB_LP (IRQ 20), the RM-08's USB device (`tasks::link`).
pub const LINK_IRQ: Option<(u16, unsafe extern "C" fn())> = Some((at32_usbd::at32::IRQ_USB_LP, crate::tasks::link::usb_isr));
/// The receive audio's tap (LINK-78): the DSP task's decoder samples, each capture half, to the USB sound card.
pub const RX_TAP: Option<fn(&[i16])> = Some(crate::tasks::link::uac_rx);
/// Whether the USB sound card wants the receive audio captured: the host has the IN stream's alternate 1.
#[inline(always)]
pub fn rx_tap_on() -> bool {
    crate::tasks::link::uac_in_on()
}

// Keys: five front keys straight to ground (pull-ups), stock's raw codes 0-5 (scan 0x08016658, master init 0x08017044:
// port C mask 0x019F, port E mask 0x000D, both input pull-up) (C); which printed key each is: stock's actions against
// the manual (L). The mic on UART4 (`ferrite_core::mic`).
pub const KEY_DASH: Pin = pin(GPIOC, 0); // raw 0, "—"
pub const KEY_EXIT: Pin = pin(GPIOC, 1); // raw 5
pub const KEY_MENU: Pin = pin(GPIOC, 2); // raw 4
pub const KEY_BAND: Pin = pin(GPIOC, 3); // raw 1
pub const KEY_PUSH: Pin = pin(GPIOC, 4); // raw 3, the channel knob's push
/// The front keys in the order the input task reads them, with the code each goes to the UI as
/// (`ferrite_core::keys::RM08_CODES`).
pub static FRONT_KEYS: [(Pin, u8); 5] = [(KEY_DASH, 27), (KEY_BAND, 28), (KEY_PUSH, 29), (KEY_MENU, 30), (KEY_EXIT, 31)];
/// PTT A and B, plain inputs with pull-up, low = pressed (stock 0x0801D9C4: PE2 keys band index 0, PE3 index 1) (C for
/// the pins; which jack pin is which is L). They go to the UI as the RT-950's PTT A and B codes.
pub const KEY_PTT_A: Pin = pin(GPIOE, 2); // (L) jack pin 1
pub const KEY_PTT_B: Pin = pin(GPIOE, 3); // (L) jack pin 3
pub static PTT_KEYS: [(Pin, u8); 2] =
    [(KEY_PTT_A, ferrite_core::keys::CODE_PTT_A), (KEY_PTT_B, ferrite_core::keys::CODE_PTT_B)];
/// The transmit build's names for the PTT inputs, the RT-950's (`tasks/radio/tx.rs`: TX-42's released-since-boot
/// guard, SAFE-14's stuck PTT and SND-12.7's mic): PTT A and PTT B, and the RT-950's connector PTT, which the RM-08
/// hasn't got: its PE6 is the transmit enable, an output held low, which read as a pin would be a PTT held for ever.
#[cfg(feature = "tx")]
pub const KEY_PTT: Pin = KEY_PTT_A;
#[cfg(feature = "tx")]
pub const KEY_SIDE1: Pin = KEY_PTT_B;
#[cfg(feature = "tx")]
pub const KEY_SIDE2: NoPtt = NoPtt;
/// A PTT input the RM-08 hasn't got ([`KEY_SIDE2`]): always reads released (high).
#[cfg(feature = "tx")]
#[derive(Clone, Copy)]
pub struct NoPtt;
#[cfg(feature = "tx")]
impl NoPtt {
    #[inline(always)]
    pub fn read(self) -> bool {
        true
    }
}
pub const ENC_A: Pin = pin(GPIOB, 4);
pub const ENC_B: Pin = pin(GPIOB, 5);
/// UART4 on the mic jack's pin 6: PC10 TX and PC11 RX joined outside, half duplex, 9600 (stock 0x08026608). PC10 is
/// an input with its pull-up but for the 3 ms of each reply to the mic, as stock (`hal::uart::half_duplex_send`; the
/// user, Dec 7, 2026); PC11 is read by UART4's receiver (`hal::uart::listen`).
pub const MIC_TX: Pin = pin(GPIOC, 10);
pub const MIC_RX: Pin = pin(GPIOC, 11);
pub const MIC_BAUD: u32 = 9600;

/// Outputs stock leaves low that sit by RF or audio: the audio gate PB3, APRS TX audio PC12, Bluetooth audio PC9 and PE9, the Bluetooth
/// control line PA3, PC5 and PE5 (no use found), PD4-PD7 (unused, stock drives them low).
static SAFE_LOW: [Pin; 11] = [
    AUDIO_GATE,
    pin(GPIOC, 12),
    pin(GPIOC, 9),
    BT_AUDIO,
    BT_CTL,
    pin(GPIOC, 5),
    pin(GPIOE, 5),
    pin(GPIOD, 4),
    pin(GPIOD, 5),
    pin(GPIOD, 6),
    pin(GPIOD, 7),
];

/// First code after reset and in every fault path: every RF path and the transmit enable off, PA drive at 0 V,
/// amps off and the speaker muted, chips deselected, power held. Touches no RAM.
pub fn safe_state() {
    gpio::clocks_on();
    // PA drive: hold the DAC in reset so its output cannot override the GPIO below.
    tone::dac_reset();
    for p in RF_PINS {
        p.output(false, Mode::OutPp);
    }
    for p in AMP_EN {
        p.output(false, Mode::OutPp);
    }
    SPK_MUTE.output(true, Mode::OutPp);
    for p in BK_CS {
        p.output(true, Mode::OutPp);
    }
    BK_SCK.output(false, Mode::OutPp);
    FLASH_CS.output(true, Mode::OutPp);
    for p in SAFE_LOW {
        p.output(false, Mode::OutPp);
    }
    // PA7 high from the start, as stock (0x08016F48); low only for FM broadcast.
    SI_IN[0].output(true, Mode::OutPp);
    HOLD.output(true, Mode::OutPp);
    // The mic's wire idles high through the pull-ups, as stock's UART4 idle; driven only for a reply to the mic.
    MIC_TX.config(Mode::InPu);
}

/// Called from `__pre_init`, before RAM is initialised (interrupts already masked): the safe state, then
/// the bootloader's SysTick and interrupts off.
pub fn before_ram() {
    safe_state();
    sys::quiesce();
}

/// Everything else the image needs, before any task runs.
pub fn init() {
    // A 'U' over USB asked for the stock bootloader before the reset that got here: it starts now (no return).
    crate::tasks::link::bootloader_if_asked();
    clock::init();
    time::init();
    gpio::jtag_off();
    // PA15: stock sets it high once at start and never again (role unknown); as stock.
    pin(GPIOA, 15).output(true, Mode::OutPp);
    // PE4, the local audio path: high as stock holds it whenever it isn't transmitting (the speaker and the key
    // beep then switch only PB8 and PE1; switching PE4 with them thumped, bench Dec 7, 2026).
    AMP_EN[1].output(true, Mode::OutPp);
    LED_RED.output(!LED_ACTIVE_HIGH, Mode::OutPp);
    LED_GREEN.output(!LED_ACTIVE_HIGH, Mode::OutPp);
    SCREEN_LIGHT.output(false, Mode::OutPp);
    KNOB_SW.config(Mode::InPu);
    for (p, _) in FRONT_KEYS.into_iter().chain(PTT_KEYS) {
        p.config(Mode::InPu);
    }
    ENC_A.config(Mode::InPu);
    ENC_B.config(Mode::InPu);
    MIC_RX.config(Mode::InPu);
    SI_RST.output(false, Mode::OutPp); // SI4732 held in reset until its driver needs it
    // GPS and Bluetooth modules start powered down. The Bluetooth module (not the RT-950's BT513) is powered by its
    // own task once 0 9 2 1 is on (`tasks::bt08`, board/rm08_bt.rs).
    GPS_PWR_N.output(true, Mode::OutPp);
    BT_PWR.output(false, Mode::OutPp);
    pin(GPIOB, 10).config(Mode::InFloat);
    pin(GPIOA, 9).config(Mode::InFloat);
    // PWR-23: no input left floating: PA4 (DAC1 audio) analog until its first use; PC7 and PC8 (lines from the
    // Bluetooth module) pulled up as stock does.
    pin(GPIOA, 4).config(Mode::Analog);
    pin(GPIOC, 7).config(Mode::InPu);
    pin(GPIOC, 8).config(Mode::InPu);
    BK_SDA.config(Mode::InPu);
    SI_SCL.config(Mode::InPu);
    SI_SDA.config(Mode::InPu);
}

/// Any fault, stray interrupt or panic: interrupts off first so nothing else runs, then the safe state,
/// red LED on, and a stop ([`stop`]), powered.
///
/// Not SAFE-8.1's restart on the RM-08: any reset drops the power hold (PC15) until the bootloader sets it ~100 ms
/// later, so a reset switched the radio off and the fault's record in RAM went with the power (the bench's reset of
/// Dec 9, 2026 left no trace). Stopped, it stays on with the red LED, the record kept; the knob's restart from the
/// stop ([`stop`]) keeps it too, and that start reports it (SAFE-8.2: "Radio restarted after a fault", and
/// `restart after=fault pc=...` in the link's readback and the terminal).
pub fn fault() -> ! {
    fault_at(None)
}

/// [`fault`], with the faulting address when known.
pub fn fault_at(pc: Option<u32>) -> ! {
    cortex_m::interrupt::disable();
    safe_state();
    // Off the USB bus: the host sees the radio leave (D+ held low until the restart or for as long as it is stopped).
    at32_usbd::at32::disconnect();
    LED_RED.output(LED_ACTIVE_HIGH, Mode::OutPp);
    let again = crate::restart::fault(pc);
    // No fault report on a cable: the RM-08 has none (UART4 is the mic's line, never sent on; `bringup::fault` returns
    // at once for `CABLE` false). The address is kept for the next start (`restart`), which shows it.
    crate::bringup::fault(pc, again);
    stop()
}

/// SAFE-8.1: one restart too many in a row, found at start-up: the safe state, the red LED, stopped.
pub fn stopped() -> ! {
    cortex_m::interrupt::disable();
    safe_state();
    at32_usbd::at32::disconnect();
    LED_RED.output(LED_ACTIVE_HIGH, Mode::OutPp);
    stop()
}

/// Stopped (SAFE-8.1): the safe state and the red LED, powered, until the knob is held for the power-off, as the
/// RT-950's stops until its switch goes off. The RM-08's PE0 is a push button, high whenever it is let go, so the
/// RT-950's "switch reads off" can't be the signal here: that switched a stopped RM-08 off within a second. Instead,
/// once the knob has read released (the press that powered the radio on, or that was held through a fault, doesn't
/// count), held [`STOP_HOLD_READS`] reads in a row asks for the power-off; the hold is released once the knob is let go
/// again (stock's order, [`PowerHold`]), and if the radio is still powered half a second later (the knob pressed
/// again and held, as for a power-on), a start that reports the fault ([`crate::restart::by_hand`]). Interrupts are off and the clock may be anything here, so the waits are counted in cycles.
fn stop() -> ! {
    KNOB_SW.config(Mode::InPu);
    let (mut armed, mut held) = (false, 0u32);
    loop {
        crate::hal::wdt::feed();
        cortex_m::asm::delay(STOP_READ_CYCLES);
        if KNOB_SW.read() {
            armed = true;
            held = 0;
            continue;
        }
        if !armed {
            continue;
        }
        held += 1;
        if held < STOP_HOLD_READS {
            continue;
        }
        // Held: now wait for it to be let go (released this many reads in a row), then let the power go.
        let mut up = 0u32;
        while up < STOP_OFF_READS {
            crate::hal::wdt::feed();
            cortex_m::asm::delay(STOP_READ_CYCLES);
            up = if KNOB_SW.read() { up + 1 } else { 0 };
        }
        HOLD.output(false, Mode::OutPp);
        for _ in 0..STOP_RELEASE_READS {
            crate::hal::wdt::feed();
            cortex_m::asm::delay(STOP_READ_CYCLES);
        }
        // pressed again (as for a power-on): a start that keeps the fault's address, so it says why it stopped
        crate::restart::by_hand();
        sys::reboot();
    }
}

/// [`stop`]'s pace: 10,000 cycles a read (83 us at 120 MHz, 1.25 ms at the 8 MHz reset clock).
const STOP_READ_CYCLES: u32 = 10_000;
/// The knob let go this many reads in a row (50 ms at 120 MHz) before the power hold is released.
const STOP_OFF_READS: u32 = 600;
/// The knob held this many reads in a row for the power-off (1 s at 120 MHz, the normal power-off's hold; 15 s at the
/// 8 MHz reset clock, only for a fault before the clock is set up).
const STOP_HOLD_READS: u32 = 12_000;
const STOP_RELEASE_READS: u32 = 6_000;

/// The speaker as the Radio task switches it (with PB8 and PE4, `AMP_EN`): stock's arbiter moves the mute (PE1) and the
/// audio gate (PB3) with PB8 (0x08023A50, 0x08023AE8): on, PE1 low and PB3 high; off, PE1 high and PB3 low, but for a
/// running capture, whose audio PB3 gates too ([`capture_gate`]).
/// LINK-82: the link's speaker mute ([`link_mute`]) holds PE1 high whatever this asks; PB3 and Bluetooth's route
/// still follow it.
#[inline(always)]
pub fn speaker(on: bool) {
    critical_section::with(|_| {
        SPK_ON.store(on, Relaxed);
        RELAYING.store(false, Relaxed);
        spk_pins();
    });
    bt_speaker(on);
}

/// XB-6: a crossband pass, keyed: the audio gate stays open for the audio it passes on, the speaker as `on`. The next
/// [`speaker`] ends it.
#[cfg(feature = "tx")]
pub fn relay_audio(on: bool) {
    critical_section::with(|_| {
        SPK_ON.store(on, Relaxed);
        RELAYING.store(true, Relaxed);
        spk_pins();
    });
    bt_speaker(on);
}

/// A key-up with the mic (`mic_route`) and its end, for the Bluetooth task: a connected headset's mic (rm08_bt).
pub static VOICE_KEYED: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "tx")]
pub fn voice_key(on: bool) {
    VOICE_KEYED.store(on, Relaxed);
}
/// LINK-36.4: the PTTs a Bluetooth headset holds (`ferrite_core::stuck`'s bits; rm08_bt writes it), read with the
/// wired ones.
pub static BT_PTT: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
/// The module holds the audio route now.
pub fn bt_routed() -> bool {
    BT_ROUTE.load(Relaxed)
}

/// The capture started or stopped (`hal::audio`, after it set `CAPTURING`): the audio gate (PB3) opens for it with the
/// speaker off, or closes again. The DSP task preempts the Radio task: both write the pins with interrupts off.
pub fn capture_gate() {
    critical_section::with(|_| spk_pins());
}

/// PE1 and PB3 as [`rm08_speaker`] has them now (interrupts off).
#[inline(always)]
fn spk_pins() {
    let keyed = crate::chan::RF_STATE.load(Relaxed) & crate::chan::RF_BUSY_KEYED != 0;
    let p = rm08_speaker(SPK_ON.load(Relaxed), LINK_MUTE.load(Relaxed), crate::hal::audio::CAPTURING.load(Relaxed), keyed, RELAYING.load(Relaxed));
    SPK_MUTE.write(p.mute);
    AUDIO_GATE.write(p.gate);
}

/// The speaker as [`speaker`] last set it, and the link's speaker mute (LINK-82).
static SPK_ON: AtomicBool = AtomicBool::new(false);
static RELAYING: AtomicBool = AtomicBool::new(false);
static LINK_MUTE: AtomicBool = AtomicBool::new(false);

/// LINK-82: the link's speaker mute (the UI task each pass, `App::speaker_off`): only PE1, the speaker amp's mute.
/// Not PB3 (AUDIO_GATE): the receive audio PA2 captures, which the USB sound card streams to the head, passes it;
/// not PB8, PE4 nor Bluetooth's PC9, which the Radio task's audio paths own. Not saved: off at
/// power-on (the App's state, which starts off).
pub fn link_mute(off: bool) {
    critical_section::with(|_| {
        if LINK_MUTE.swap(off, Relaxed) != off {
            spk_pins();
        }
    });
}

/// A pin the RM-08 doesn't have ([`RELAY`]): what is written is kept and read back, and reaches no pin.
#[derive(Clone, Copy)]
pub struct NoPin(&'static AtomicBool);

impl NoPin {
    pub fn write(self, v: bool) {
        self.0.store(v, Relaxed);
    }
    pub fn read(self) -> bool {
        self.0.load(Relaxed)
    }
}

/// Set by the input task when the knob has been held for the power-off ([`ask_power_off`]); never cleared (the
/// power-off ends in the power going or a restart).
static OFF_ASKED: AtomicBool = AtomicBool::new(false);

/// The knob held for the power-off (the input task, `tasks::input`): the UI's power switch reads "off" from now on.
pub fn ask_power_off() {
    OFF_ASKED.store(true, Relaxed);
}

/// The shared code's power switch (the RT-950's PE0, high = switched off): on the RM-08, "off" is the knob held for
/// the power-off ([`ask_power_off`]), which the UI task then carries out as the RT-950's switch-off (PWR-17).
#[derive(Clone, Copy)]
pub struct PowerSw;

impl PowerSw {
    /// True once the power-off has been asked for.
    pub fn read(self) -> bool {
        OFF_ASKED.load(Relaxed)
    }
}

/// The shared code's power hold. Stock's power-off (0x08010DB0-0x08010E56, C): settings saved, backlight and PE4
/// off, then it waits, polling every 10 ms, until the knob reads released, then clears PC15, waits 500 ms and restarts.
/// Released while the knob is still held, the radio would stay powered through the switch and the UI's restart would
/// start it again, so [`PowerHold::write`]`(false)` waits for the release too (the watchdog fed: the UI task is at
/// the end of its power-off and nothing else waits on it).
#[derive(Clone, Copy)]
pub struct PowerHold;

impl PowerHold {
    pub fn write(self, on: bool) {
        if on {
            HOLD.write(true);
            return;
        }
        // Off the USB bus first: the host sees the radio go now, not when the supply falls.
        crate::tasks::link::usb_off();
        let mut up = 0u32;
        while up < RELEASE_READS {
            crate::hal::wdt::feed();
            time::delay_us(1000);
            up = if KNOB_SW.read() { up + 1 } else { 0 };
        }
        HOLD.write(false);
    }
    /// As [`Pin::output`]: held is set at once, released as [`PowerHold::write`] releases it. (The reader image's.)
    #[allow(dead_code)]
    pub fn output(self, on: bool, m: Mode) {
        if on {
            HOLD.output(true, m);
        } else {
            self.write(false);
        }
    }
}

/// The knob read released this many ms in a row before the power hold is let go ([`PowerHold`]).
const RELEASE_READS: u32 = 20;

// ---- Bluetooth audio route (the RM-08's Bluetooth task, `tasks::bt08`) ----

/// PC9: audio to the Bluetooth module (stock's arbiter raises it with the speaker while Bluetooth audio is connected).
const BT_PC9: Pin = pin(GPIOC, 9);
/// The module holds the audio route (`BT_CONN`): PE4 low, PE9 high, PC9 with the speaker.
static BT_ROUTE: AtomicBool = AtomicBool::new(false);

/// The Bluetooth task: the module has the audio route (stock on `BT_CONN`: PE4 low, PE9 high) or not (`BT_DISCN`,
/// off: PE4 high, PE9 and PC9 low).
pub fn bt_route(on: bool) {
    BT_ROUTE.store(on, Relaxed);
    AMP_EN[1].write(!on);
    BT_AUDIO.write(on);
    if !on {
        BT_PC9.write(false);
    }
}

/// With the speaker ([`speaker`]): while the module holds the route, PC9 follows the speaker and PE4 stays low
/// (the Radio task's speaker raised it just before).
#[inline(always)]
fn bt_speaker(on: bool) {
    if BT_ROUTE.load(Relaxed) {
        AMP_EN[1].write(false);
        BT_PC9.write(on);
    }
}
