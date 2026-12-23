//! SSTV-4 (ferrite#521): the store's picture-row ring against the slowest the store can be while a picture comes
//! in. The fastest mode is Robot 36: a frame every 150 ms and its rows in pairs, both at the end of each odd frame
//! (`usstv::Mode::lines_of`), so two rows every 300 ms; the UI task hands over every row the DSP task holds in one
//! turn (`SSTV_EV`, up to `SSTV_ROWS`' four). The store's worst job then is a settings save that erases the other
//! copy's sector (decision 377): tSE up to 300 ms on the Zbit ZB25VQ32D (every one of Alex's radios), 400 ms on
//! the Winbond W25Q32JV (datasheet maxima), with tPP up to 2.4 / 3 ms a page.
//!
//! The chip here takes that long; the main loop is modelled as on the radio (SAFE-8.6): the store's writer runs one
//! job at a time and its waits poll the UI task every 1 ms, which feeds the rows as they come and asks for a save
//! now and then. On a chip that can't suspend (SAFE-1.3: neither Winbond nor Zbit) a UI read waits out the erase,
//! so the rows meanwhile come in one burst after it: modelled too. Every row must reach its slot, unchanged.

use ferrite_app::chan::ChannelStore;
use ferrite_app::data::NoData;
use ferrite_app::settings::Settings;
use ferrite_app::App;
use ferrite_core::sstv::{self, ROW_LEN};
use ferrite_core::usstv;
use ferrite_store::sim::SimFlash;
use ferrite_store::{FlashStore, Nor, Result};
use std::cell::Cell;

thread_local! {
    /// The clock, µs.
    static NOW: Cell<u64> = const { Cell::new(0) };
    /// The UI task's turn, run at every pause of the store's wait (the main loop polls the tasks there).
    static UI: Cell<Option<*mut dyn FnMut()>> = const { Cell::new(None) };
    /// The erase under way ends then (µs), and the erases so far.
    static ERASE_END: Cell<u64> = const { Cell::new(0) };
    static ERASES: Cell<u32> = const { Cell::new(0) };
}

fn now() -> u64 {
    NOW.with(|n| n.get())
}

/// The simulated chip, as slow as the datasheet allows: a program or erase keeps it busy that long.
struct Slow {
    f: SimFlash,
    busy_until: u64,
    program_us: u64,
    erase_us: u64,
}

impl Nor for Slow {
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result {
        self.f.read(addr, buf)
    }
    fn start_program(&mut self, addr: u32, data: &[u8]) -> Result {
        self.busy_until = now() + self.program_us;
        self.f.start_program(addr, data)
    }
    fn start_erase(&mut self, addr: u32) -> Result {
        self.busy_until = now() + self.erase_us;
        ERASE_END.with(|e| e.set(self.busy_until));
        ERASES.with(|e| e.set(e.get() + 1));
        self.f.start_erase(addr)
    }
    fn busy(&mut self) -> Result<bool> {
        Ok(now() < self.busy_until)
    }
    fn pause() {
        NOW.with(|n| n.set(n.get() + 1000));
        if let Some(ui) = UI.with(|u| u.get()) {
            // SAFETY: set and cleared by `picture` around its run, the closure alive meanwhile
            unsafe { (*ui)() };
        }
    }
    async fn pause_async() {}
}

type Store = FlashStore<Slow, NoData>;

fn app() -> App {
    let set: &'static mut Settings = Box::leak(Box::new(Settings::DEFAULT));
    let alert = Box::leak(Box::new(ferrite_app::screens::alert::AlertInfo::NONE));
    App::new(set, alert)
}

/// Row `y`'s bytes, different in every row and pass.
fn row_bytes(y: u16, pass: u32) -> [u8; ROW_LEN] {
    core::array::from_fn(|i| (i as u32 ^ (y as u32 * 7 + pass * 13)) as u8)
}

fn row_px(y: u16, pass: u32) -> [u16; sstv::WIDTH] {
    let b = row_bytes(y, pass);
    core::array::from_fn(|x| u16::from_le_bytes([b[2 * x], b[2 * x + 1]]))
}

/// When each row of a Robot 36 picture reaches the UI task, µs from its start (the decoder's own timing).
fn robot36() -> Vec<(u64, u16)> {
    let m = &usstv::mode::ROBOT36;
    let mut at = Vec::new();
    for f in 0..m.frames {
        let end = m.lead_us() as u64 + (f as u64 + 1) * m.frame_us() as u64;
        at.extend(m.lines_of(f).map(|y| (end, y)));
    }
    at
}

struct Run {
    program_us: u64,
    erase_us: u64,
    /// A save asked for every `save_every` µs from `save_at`.
    save_at: u64,
    save_every: u64,
    /// The UI task waits out an erase (a chip without suspend): no turn while the chip erases.
    ui_waits_erase: bool,
}

/// One Robot 36 picture into slot 1 under `r`; the rows refused, and the erasing saves made.
fn picture(r: &Run, pass: u32) -> (Vec<u16>, u32) {
    NOW.with(|n| n.set(0));
    ERASE_END.with(|e| e.set(0));
    let st: Store = FlashStore::mount(Slow { f: SimFlash::new(), busy_until: 0, program_us: r.program_us, erase_us: r.erase_us }, NoData);
    let a = app();
    st.set_deferred(true);
    let slot = 1;
    assert!(st.data().picture_erase(slot));
    while let Some(j) = st.next_job() {
        assert!(st.run(j));
    }
    let t0 = now();
    let rows = robot36();
    let (mut next, mut refused, mut next_save) = (0, Vec::new(), t0 + r.save_at);
    let mut erasing_saves = 0;
    // the DSP task's rows, kept in the ring at their own time, and their events waiting for the UI task
    let mut events: Vec<(u16, u8)> = Vec::new();
    let mut ui = || {
        while next < rows.len() && t0 + rows[next].0 <= now() {
            let y = rows[next].1;
            match sstv::ROW_RING.put(&row_px(y, pass)) {
                Some(i) => events.push((y, i)),
                None => refused.push(y),
            }
            next += 1;
        }
        if r.ui_waits_erase && now() < ERASE_END.with(|e| e.get()) {
            return;
        }
        for (y, i) in events.drain(..) {
            assert!(st.data().picture_row(sstv::row_addr(slot, y), i), "the queue has room");
        }
        if now() >= next_save && st.save(&a) {
            next_save += r.save_every;
        }
    };
    let p: *mut (dyn FnMut() + '_) = &mut ui;
    // SAFETY: the closure outlives every use: cleared below before it goes
    UI.with(|u| u.set(Some(unsafe { std::mem::transmute::<*mut (dyn FnMut() + '_), *mut (dyn FnMut() + 'static)>(p) })));
    let end = t0 + rows.last().unwrap().0 + 1_000_000;
    while now() < end {
        // the UI task's turn, then the store's work (one job), as the main loop does
        // SAFETY: as above
        unsafe { (*p)() };
        match st.next_job() {
            Some(j) => {
                let saving = matches!(j, ferrite_store::store::Job::Save { .. });
                let e = ERASES.with(|e| e.get());
                st.run(j);
                erasing_saves += (saving && ERASES.with(|e| e.get()) > e) as u32;
            }
            None => NOW.with(|n| n.set(n.get() + 1000)),
        }
    }
    UI.with(|u| u.set(None));
    assert_eq!(next, rows.len(), "every row was handed over");
    for &(_, y) in &rows {
        if refused.contains(&y) {
            continue;
        }
        let mut b = [0u8; ROW_LEN];
        assert!(st.data().data_read(sstv::row_addr(slot, y), &mut b));
        assert!(b == row_bytes(y, pass), "row {y} reached its slot changed");
    }
    (refused, erasing_saves)
}

/// SSTV-4: no row of a Robot 36 picture is lost while a settings save erases its sector at the datasheet's slowest
/// (Zbit 300 ms, Winbond 400 ms), whatever the save's timing against the row pairs (it moves through the whole 300
/// ms between them), on a chip that suspends for the UI's reads and on one that makes them wait.
#[test]
fn robot36_rows_survive_the_slowest_save() {
    let mut erasing = 0;
    for (program_us, erase_us) in [(2_400, 300_000), (3_000, 400_000)] {
        for ui_waits_erase in [false, true] {
            for (k, phase) in (0..300_000).step_by(10_000).enumerate() {
                // a save every 1.21 s, drifting against the pairs (faster than the radio's 2 s, PWR-26.14); one in six or so erases
                let r = Run { program_us, erase_us, save_at: phase, save_every: 1_210_000, ui_waits_erase };
                let (refused, e) = picture(&r, k as u32);
                erasing += e;
                assert!(refused.is_empty(), "{erase_us} us erase, phase {phase} us, waits {ui_waits_erase}: rows {refused:?} refused");
            }
        }
    }
    assert!(erasing > 100, "the saves erased ({erasing} times)");
}
