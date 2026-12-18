//! The fault path's report (firmware/src/board/ calls it after the safe state): straight to the cable, polled.
//! The reader never restarts after a fault ([`crate::restart`]), so `_restarting` is always false.
pub fn fault(pc: Option<u32>, _restarting: bool) {
    if !crate::board::CABLE {
        return; // no cable on this radio (the RM-08's UART4 is its mic line: never sent on)
    }
    let uart = crate::report::UART_CPS;
    crate::hal::uart::write(uart, b"\r\n*** FAULT: safe state, red LED, stopped");
    if let Some(pc) = pc {
        let mut h = *b"; pc 0x00000000";
        for i in 0..8 {
            h[7 + i] = b"0123456789ABCDEF"[(pc >> ((7 - i) * 4)) as usize & 15];
        }
        crate::hal::uart::write(uart, &h);
    }
    crate::hal::uart::write(uart, b"\r\n");
}
