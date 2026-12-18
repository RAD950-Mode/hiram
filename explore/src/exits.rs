//! The two ways out, from every page and from the fault path: off (PC15 low) and the stock bootloader.
use crate::board::{KEY_EXIT, HOLD, KNOB_SW};
use crate::hal::gpio::Mode;
use crate::hal::{irq, time, wr};
use crate::screen::Screen;
use ferrite_explore::pages::{self, View};

/// What [`power_off`] leaves on the About page when the radio is still running afterwards.
pub const STILL_ON: &str = "PC15 low did not switch off: still running";

fn say(lcd: Option<&mut Screen>, title: &[u8], lines: &[&[u8]]) {
    if let Some(lcd) = lcd {
        let mut sc = pages::Screen::default();
        pages::message(title, lines, &mut sc);
        View::new().draw(lcd, &sc);
    }
}

/// Busy ms (the cycle counter: works with interrupts off, in the fault path too).
fn wait_ms(ms: u32) {
    time::delay_ms_busy(ms)
}

/// The power knob held down (PE0 low).
pub fn knob_down() -> bool {
    !KNOB_SW.read()
}

/// The key on PC1 held down.
pub fn pc1_down() -> bool {
    !KEY_EXIT.read()
}

/// Off as stock switches off (0x08010E4A: PC15 low): the power hold released. The knob is still held when this
/// runs and may keep the radio powered while it is, so the hold stays released until the knob has been let go for
/// 1.5 s. Still running then: PC15 back high, and the reason for the About page.
pub fn power_off(mut lcd: Option<&mut Screen>) -> &'static str {
    say(
        lcd.as_deref_mut(),
        b"Switching off",
        &[b"PC15 (power hold) is low now.", b"Let go of the knob: the radio should go off."],
    );
    HOLD.output(false, Mode::OutPp);
    // up to 30 s for the knob to be let go, then 1.5 s for the supply to fall
    let mut up = 0;
    for _ in 0..3000 {
        up = if knob_down() { 0 } else { up + 1 };
        if up >= 5 {
            break;
        }
        wait_ms(10);
    }
    wait_ms(1500);
    HOLD.output(true, Mode::OutPp);
    say(lcd, b"Still running", &[STILL_ON.as_bytes(), b"Write this down. Back to the pages."]);
    wait_ms(1500);
    STILL_ON
}

/// The stock bootloader, entered with no reset and the two update keys reading as held
/// (`firmware/src/board/rm08_boot.rs` `jump_into_bootloader`, bench-confirmed Dec 7, 2026). Stock's own jump (its
/// 'U', V0.14 0x08010F82) switches the RM-08 off: with no keys held the bootloader hands back to the app through a
/// reset of every GPIO port, PC15 (the power hold) with them. Before it, this image's receivers are stopped and the
/// GPS and Bluetooth modules powered down; the jump then turns every interrupt and peripheral off but the GPIO ports.
pub fn bootloader(lcd: Option<&mut Screen>) -> ! {
    say(lcd, b"Bootloader", &[b"Starting the stock bootloader.", b"Nothing was written."]);
    wait_ms(300);
    cortex_m::interrupt::disable();
    crate::listen::stop_all();
    // the modules this image may have powered: GPS and Bluetooth off again
    crate::board::GPS_PWR_N.output(true, Mode::OutPp);
    crate::board::BT_CTL.output(false, Mode::OutPp);
    crate::board::BT_PWR.output(false, Mode::OutPp);
    crate::boot::jump_into_bootloader()
}
