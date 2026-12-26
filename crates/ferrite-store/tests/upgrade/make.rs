//! Writes one release's image and what is in it into $UPGRADE_OUT (`tools/upgrade_image.py` copies this and
//! fill.rs into the release's tree as `tests/upgrade_make.rs` and runs it there).
#[path = "upgrade_make/fill.rs"]
#[allow(clippy::all)]
mod fill;

#[test]
fn make() {
    let out = std::path::PathBuf::from(std::env::var("UPGRADE_OUT").expect("UPGRADE_OUT"));
    let mut f = fill::fill();
    std::fs::write(out.join("flash.raw"), fill::sectors(&mut f)).unwrap();
    let s: fill::Store = ferrite_store::FlashStore::mount(f, ferrite_app::data::NoData);
    let (mut o, mut a) = fill::read(&s);
    let left = [fill::at_default(a.settings()), fill::aprs_at_default(&s)].concat();
    assert!(left.is_empty(), "this release doesn't keep: {left:?}");
    fill::record_groups(&mut o, &a);
    let lines = fill::dump(&s, &mut a);
    fill::dump_group(&mut o, &lines);
    std::fs::write(out.join("holds.json"), o.json()).unwrap();
    // The release's older image read by it, or another's (going back): UPGRADE_READ, raw as above
    if let Ok(p) = std::env::var("UPGRADE_READ") {
        let raw = std::fs::read(p).unwrap();
        let mut f = ferrite_store::sim::SimFlash::new();
        for r in raw.chunks(4 + 4096) {
            let at = u32::from_le_bytes(r[..4].try_into().unwrap());
            for (i, page) in r[4..].chunks(256).enumerate() {
                let _ = ferrite_store::Nor::start_program(&mut f, at + 256 * i as u32, page);
            }
        }
        let s: fill::Store = ferrite_store::FlashStore::mount(f, ferrite_app::data::NoData);
        let (mut o, mut a) = fill::read(&s);
        let lines = fill::dump(&s, &mut a);
        fill::dump_group(&mut o, &lines);
        std::fs::write(out.join("read.json"), o.json()).unwrap();
    }
}
