//! SAFE-8.1, SAFE-8.2 (decision 364): a fault or a hang ends in a restart, not a stop, and the next start says so.
//! A fault keeps its address in RAM the start-up code doesn't clear (`.uninit`), then resets; a hang is the
//! watchdog's reset (hal::wdt). Three restarts without a minute of running between them stop the radio in the
//! safe state with the red LED, as every fault did before, so a fault at start can't loop for ever. A power cut
//! (the battery out) loses the record: the next start is an ordinary one.
use core::mem::MaybeUninit;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

const MAGIC: u32 = 0xFE77_1E5A;
/// Restarts in a row before the radio stays stopped.
pub const MAX_IN_A_ROW: u32 = 3;
/// Running this long clears the count (SAFE-8.1).
pub const SETTLED_MS: u64 = 60_000;
/// `pc` for a watchdog reset (no address).
pub const HANG: u32 = 1;
/// SAFE-8.3: `pc` for the main stack reaching its floor (`hal::sys::stack_at_floor`): "pc 0x2" in the cable log and
/// the readback's `restart` line.
pub const STACK: u32 = 2;

/// [MAGIC, pc (0: none known), restarts in a row, a check word]. The stock bootloader runs between the reset and
/// Ferrite and uses RAM of its own: a record it overwrote fails the check and reads as no record.
#[link_section = ".uninit.RESTART"]
static mut REC: MaybeUninit<[u32; 4]> = MaybeUninit::uninit();

/// This start's restart, for the UI task (SAFE-8.2): 0 none, [`HANG`], or the fault's address (the high bit set
/// when it is unknown); and the restarts in a row.
pub static RESTARTED: AtomicU32 = AtomicU32::new(0);
pub static IN_A_ROW: AtomicU32 = AtomicU32::new(0);
/// SAFE-8.4: where a hang was (`ferrite_core::hangmark`'s four bytes), for the UI task; 0 after any other start.
pub static HUNG_AT: AtomicU32 = AtomicU32::new(0);

const HERE_MAGIC: u32 = 0x4E1E_AB0C;
/// HUNG_AT's flag for a place read back (the Radio byte's values stay under 0x80).
const HUNG_VALID: u32 = 1 << 31;
/// SAFE-8.4 (decision 547): [HERE_MAGIC, the marks], written as the radio runs and read after a watchdog reset. The
/// check word is written once at start: a record the bootloader overwrote fails it and reads as nowhere.
#[link_section = ".uninit.RESTART"]
static mut HERE: MaybeUninit<[u32; 2]> = MaybeUninit::uninit();

/// SAFE-8.4 (#559): the bands the redraw under way has sent to the panel (`ferrite_ui::canvas`'s band hook), kept
/// with the marks: a hang at `ui.draw.render` says how far the redraw got. Read only when [`HERE`] checks.
#[link_section = ".uninit.RESTART"]
static mut BAND: MaybeUninit<u32> = MaybeUninit::uninit();
/// SAFE-8.4 (#559): after a hang, [`BAND`] as it was (0 after any other start).
pub static HUNG_BAND: AtomicU32 = AtomicU32::new(0);

/// SAFE-8.4 (#559): the redraw's bands so far (0 as it starts).
#[inline(always)]
pub fn mark_band(n: u32) {
    // SAFETY: a plain volatile store to a word of our own.
    unsafe { write_volatile(addr_of_mut!(BAND) as *mut u32, n) }
}

/// SAFE-8.4 (#559): [`BAND`] now.
#[inline(always)]
pub fn band_mark() -> u32 {
    // SAFETY: as in `mark_band`.
    unsafe { read_volatile(addr_of!(BAND) as *const u32) }
}

/// SAFE-8.5: the step byte now (a clock switch puts it back after marking its own parts).
pub fn step_mark() -> u8 {
    // SAFETY: a byte of a static, read as `mark_irq` does
    unsafe { read_volatile((addr_of!(HERE) as *const u8).add(4 + ferrite_core::hangmark::STEP)) }
}

/// SAFE-8.4: one byte of the marks (`ferrite_core::hangmark::{THREAD, STEP, IRQ, RADIO}`): a single store, so tasks
/// and interrupts never overwrite each other's bytes.
#[inline(always)]
pub fn mark(byte: usize, v: u8) {
    // SAFETY: a byte inside HERE's second word (byte < 4 at every call site); a plain volatile store.
    unsafe { write_volatile((addr_of_mut!(HERE) as *mut u8).add(4 + (byte & 3)), v) }
}

/// SAFE-8.4: a thread task and its step.
#[inline(always)]
pub fn mark_task(task: u8, step: u8) {
    mark(ferrite_core::hangmark::THREAD, task);
    mark(ferrite_core::hangmark::STEP, step);
}

/// SAFE-8.4: the Radio task's step.
#[inline(always)]
pub fn mark_radio(step: u8) {
    mark(ferrite_core::hangmark::RADIO, step);
}

/// SAFE-8.4: the interrupt executor running now; the one it interrupted, to put back after.
#[inline(always)]
pub fn mark_irq(e: u8) -> u8 {
    // SAFETY: as in `mark`.
    let was = unsafe { read_volatile((addr_of!(HERE) as *const u8).add(4 + ferrite_core::hangmark::IRQ)) };
    mark(ferrite_core::hangmark::IRQ, e);
    was
}

fn check(pc: u32, n: u32) -> u32 {
    MAGIC ^ pc.rotate_left(7) ^ n.rotate_left(19)
}

fn read() -> Option<(u32, u32)> {
    // SAFETY: plain words in RAM, reached only through these volatile accesses (interrupts are off at start-up and
    // in the fault path; the settle clear writes from thread mode alone).
    let r = unsafe { read_volatile(addr_of!(REC) as *const [u32; 4]) };
    (r[0] == MAGIC && r[3] == check(r[1], r[2])).then_some((r[1], r[2]))
}

fn write(pc: u32, n: u32) {
    // SAFETY: as in `read`.
    unsafe { write_volatile(addr_of_mut!(REC) as *mut [u32; 4], [MAGIC, pc, n, check(pc, n)]) }
}

/// SAFE-8.4: where this start's hang was, if it was one and the record survived.
pub fn hung_at() -> Option<u32> {
    let m = HUNG_AT.load(Relaxed);
    (m & HUNG_VALID != 0).then_some(m & !HUNG_VALID)
}

/// The fault path: the address kept with the count; whether to restart (false: the radio stays stopped).
pub fn fault(pc: Option<u32>) -> bool {
    let n = read().map_or(0, |(_, n)| n) + 1;
    write(pc.unwrap_or(1 << 31), n);
    n < MAX_IN_A_ROW
}

/// At start-up (reset cause `cause`, `hal::sys::RESET_*`): what this start follows, kept for the UI task. False
/// when it is one restart too many: the caller stops in the safe state.
pub fn at_start(cause: u32) -> bool {
    use crate::hal::sys::{RESET_POR, RESET_WDT};
    let rec = if cause & RESET_POR != 0 { None } else { read() };
    let (pc, n) = match rec {
        // the fault path's own reset
        Some((pc, n)) if pc != 0 && cause & RESET_WDT == 0 => (pc, n),
        // a hang: the watchdog ran out
        _ if cause & RESET_WDT != 0 => (HANG, rec.map_or(0, |(_, n)| n) + 1),
        // an ordinary start (power, the updater's reset, `reboot`): no restart, the count from before kept
        Some((_, n)) => (0, n),
        None => (0, 0),
    };
    // SAFE-8.4: a hang's place, then the marks cleared for this run
    // SAFETY: as in `read`; start-up, before any task runs.
    let here = unsafe { read_volatile(addr_of!(HERE) as *const [u32; 2]) };
    if pc == HANG && here[0] == HERE_MAGIC {
        HUNG_AT.store(here[1] | HUNG_VALID, Relaxed);
        HUNG_BAND.store(band_mark(), Relaxed);
    }
    mark_band(0);
    // SAFETY: as above.
    unsafe { write_volatile(addr_of_mut!(HERE) as *mut [u32; 2], [HERE_MAGIC, 0]) };
    write(0, n); // the address is reported once; the count stays until the radio has run a minute
    if pc != 0 {
        RESTARTED.store(pc, Relaxed);
        IN_A_ROW.store(n, Relaxed);
    }
    n < MAX_IN_A_ROW || pc == 0
}

/// The RM-08's restart by hand from a fault's stop (`board::rm08`'s `stop`): the count back to 0, the fault's
/// address kept, so the start the knob makes reports it (SAFE-8.2) as a restart after a fault would.
#[allow(dead_code)] // the RT-950's stop ends in a power cut
pub fn by_hand() {
    let pc = read().map_or(0, |(pc, _)| pc);
    write(pc, 0);
}

/// A minute of running: the count back to 0.
pub fn settled() {
    write(0, 0);
}
