//! UPD-31, HOME-4 (ferrite#636): without the name fonts' part a channel name draws in UI_15B, narrower than the
//! name font it was measured in; a field must clear by the font that draws, or a shorter name left the end of a
//! longer one behind it ("ISS Repeater" then "mR3" of "ISS SSTV 70cmR3"). Its own test binary: the parts reader
//! is the process's.

use ferrite_core::part;
use ferrite_ui::assets::NAME_26;
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::gfx::{Align, BG, TEXT};
use ferrite_ui::widgets as w;
use std::sync::Mutex;

static CHIP: Mutex<Vec<(u32, Vec<u8>)>> = Mutex::new(Vec::new());

fn read(addr: u32, buf: &mut [u8]) -> bool {
    buf.fill(0xFF);
    for (at, f) in CHIP.lock().unwrap().iter() {
        for (i, b) in buf.iter_mut().enumerate() {
            if let Some(&v) = (addr + i as u32).checked_sub(*at).and_then(|o| f.get(o as usize)) {
                *b = v;
            }
        }
    }
    true
}

/// The name as Single + scope draws it (layouts::single): a 224 px field in NAME_26.
fn name(fb: &mut FrameBuffer, s: &[u8]) {
    w::field(fb, 8, 224, 43, 76, 70, w::fit(s, &NAME_26, 224), &w::st(&NAME_26, TEXT, BG, Align::Left));
}

#[test]
fn a_shorter_name_clears_a_longer_one_without_the_part() {
    // every part but the name fonts'
    *CHIP.lock().unwrap() = ferrite_sim::parts::bodies()
        .iter()
        .filter(|(k, _)| *k != part::NAMES)
        .map(|(k, b)| (k.slot.start, ferrite_sim::parts::file(k, ferrite_core::BUILD, b)))
        .collect();
    part::set_reader(read);
    part::mount();
    assert!(!part::ok(&part::NAMES));
    let (mut fb, mut fresh) = (FrameBuffer::new(), FrameBuffer::new());
    name(&mut fb, b"ISS SSTV 70cmR3");
    name(&mut fb, b"ISS Repeater");
    name(&mut fresh, b"ISS Repeater");
    let stale = (43..76).flat_map(|y| (0..240).map(move |x| (x, y))).filter(|&(x, y)| fb.at(x, y) != fresh.at(x, y)).count();
    assert_eq!(stale, 0, "pixels of the longer name left behind");
}
