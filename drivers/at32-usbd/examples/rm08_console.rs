//! How an RM-08 image gives the reader's console to USB: the clock, the D+ pulse, the block, then the console's
//! bytes through `ferrite_core::reader`'s line editor and answers. Not an image (no board start-up, no safe state,
//! no vector table for IRQ 20: it polls); checked with
//! `cargo check -p at32-usbd --example rm08_console --features example --target thumbv7em-none-eabihf`.
//!
//! A real image (the reader with `radio-rm08`) keeps its own start-up (HW.md rule 7: interrupts masked, every NVIC
//! line cleared, then clocks), implements `reader::Out` and `reader::Link` over [`UsbOut`] as below so `fdump`
//! runs unchanged (its baud argument means nothing on USB), and either polls as here or calls `poll` + `pump` from
//! IRQ 20 (USB_LP) inside a critical section shared with the console.

#![no_std]
#![no_main]

use at32_usbd::{at32, Console, Usbd};
use cortex_m_rt::entry;
use ferrite_core::reader::{self, Command, Fed, LineEdit, Out};

/// The console's output: queued, and the device pumped while the queue is full.
struct UsbOut<'a> {
    usb: &'a mut Usbd<at32::At32>,
    con: &'a mut Console,
}

impl Out for UsbOut<'_> {
    fn put(&mut self, mut b: &[u8]) {
        while !b.is_empty() {
            let n = self.con.write(b);
            b = &b[n..];
            self.usb.poll();
            self.usb.pump(self.con);
            if !self.usb.configured() {
                return; // no host: drop the output rather than wait forever
            }
        }
    }
}

fn delay_ms(ms: u32) {
    // On HICK's 8 MHz: about 8000 cycles a millisecond.
    cortex_m::asm::delay(8_000 * ms);
}

#[entry]
fn main() -> ! {
    at32::clock_hick48_acc();
    at32::disconnect_pulse(|| delay_ms(10));
    let mut usb = Usbd::new(at32::At32, at32::uid());
    usb.power_on();
    let mut con = Console::new();
    let mut edit = LineEdit::default();
    loop {
        usb.poll();
        usb.pump(&mut con);
        let Some(c) = con.read() else { continue };
        let mut out = UsbOut { usb: &mut usb, con: &mut con };
        match edit.feed(c) {
            Fed::Nothing => {}
            Fed::Echo(c) => out.put(&[c]),
            Fed::Erase => out.put(b"\x08 \x08"),
            Fed::Line => {
                out.put(b"\r\n");
                match reader::parse(edit.line()) {
                    Command::Sys => reader::sys_line(&mut out, "usb-example", 8, 0, 1024, at32::uid()),
                    Command::Mdump { addr, len } if !reader::mdump_refusal(&mut out, addr, len, 1024) => {
                        for a in (addr..addr + len).step_by(32) {
                            let n = (addr + len - a).min(32) as usize;
                            // SAFETY: inside the MCU's main flash (mdump_refusal checked the range); read only.
                            let bytes = unsafe { core::slice::from_raw_parts(a as *const u8, n) };
                            reader::mdump_line(&mut out, a, bytes);
                        }
                        reader::mdump_end(&mut out);
                    }
                    Command::Empty => {}
                    _ => out.put(b"not in this example\r\n"),
                }
                edit.clear();
                out.put(b"> ");
            }
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
