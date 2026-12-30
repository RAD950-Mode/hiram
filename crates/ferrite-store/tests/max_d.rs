//! The store's clock at its extremes: a radio left on past the millisecond clock's 49.7 days.

use ferrite_app::data::{Data, Event, NoData, Src};
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::settings::Settings;
use ferrite_app::App;
use ferrite_store::sim::SimFlash;
use ferrite_store::FlashStore;
use ferrite_ui::text::Buf;

fn app() -> App {
    App::new(Box::leak(Box::new(Settings::DEFAULT)), Box::leak(Box::new(AlertInfo::NONE)))
}

/// INBOX-6.1: what was heard ten minutes before the millisecond clock came round (49.7 days on) is ten minutes and more
/// old after it, with no clock set and with one. The store's clock went back 49.7 days: the newest entries got no age and
/// everything after them was stamped 49 days in the past.
#[test]
fn ages_go_on_past_49_days() {
    for utc in [false, true] {
        let a = app();
        let s = FlashStore::mount(SimFlash::new(), NoData);
        let e = |n: u32| Event { part: 0, src: Src::Pocsag, ago_s: 0, freq: 14_439_000, slot: 0, unread: true, id: n, x: 0, y: 0, pos: None, name: Buf::from(b"1234567"), text: Buf::from(b"a page") };
        let mut t = 0u64;
        let mut to = |s: &FlashStore<SimFlash, NoData>, until: u64| {
            while t < until {
                t = (t + 3_600_000).min(until);
                s.autosave(t as u32, &a);
            }
        };
        let wrap = 1u64 << 32;
        to(&s, wrap - 600_000);
        if utc {
            s.set_time(1_800_000_000);
        }
        let start = s.now_s();
        assert!(s.log(&e(1)));
        // (its record's age is AGO_UNKNOWN, so far off, when it reads as from the future)
        for (n, after) in [(2u32, 1_000u64), (3, 86_400_000), (4, wrap + 5_000)] {
            to(&s, wrap + after);
            let on = ((after + 600_000) / 1000) as u32;
            let now = s.now_s().wrapping_sub(start);
            assert!(now.abs_diff(on) <= 2, "utc {utc}: the store's clock moved {now} s in {on} s");
            let first = s.event(s.events() - 1).unwrap().ago_s;
            assert!(first.abs_diff(on) <= 2, "utc {utc}: the first is {first} s old, not {on}");
            assert!(s.log(&e(n)));
        }
    }
}
