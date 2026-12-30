//! Lists changed by a request that the radio's store writes later ([`FlashStore::set_deferred`]): the screens looked at
//! the list as if it were done, so they opened another item. (The simulators write at once and never showed it.)

use ferrite_app::chan::ChannelStore;
use ferrite_app::data::{Data, NoData, Op, RangePreset, ZoneCfg};
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::screens::nav::Dest;
use ferrite_app::settings::Settings;
use ferrite_app::App;
use ferrite_core::freq::mhz;
use ferrite_core::keys::Key;
use ferrite_core::msg::LiveAll;
use ferrite_store::sim::SimFlash;
use ferrite_store::{block, FlashStore};
use ferrite_ui::text::Buf;

type Store = FlashStore<SimFlash, NoData>;

struct R {
    app: App,
    st: Store,
    t: u32,
}

impl R {
    fn new(st: Store) -> R {
        let app = App::new(Box::leak(Box::new(Settings::DEFAULT)), Box::leak(Box::new(AlertInfo::NONE)));
        st.set_deferred(true);
        R { app, st, t: 1000 }
    }

    fn tick(&mut self) {
        self.t += 50;
        self.app.tick(self.t, &LiveAll::default(), &self.st);
        while self.app.pop_cmd().is_some() {}
    }

    /// A key, two passes of the UI, then the store's queue written.
    fn key(&mut self, k: Key) {
        self.app.key_down(k, self.t, &self.st);
        self.tick();
        self.app.key_up(k, self.t, &self.st);
        self.tick();
        self.write();
        self.tick();
    }

    fn write(&mut self) {
        while let Some(w) = self.app.pop_write() {
            assert!(self.st.apply(w));
        }
        while let Some(j) = self.st.next_job() {
            assert!(block(self.st.run(j)));
        }
    }
}

fn range(name: &[u8]) -> RangePreset {
    RangePreset { name: Buf::from(name), start: mhz(430), end: mhz(440), step: 10, mode: 0, narrow: true, skips: 0, resume: 0 }
}

/// MENU-23, SCAN-4: # on the range presets makes a new one and opens it. On the radio the last of the user's own opened, so
/// the name typed next went to that one; with none stored the page opened on nothing.
#[test]
fn a_new_range_is_the_one_opened() {
    for n in [0u8, 1, 2] {
        let st = FlashStore::mount(SimFlash::new(), NoData);
        while st.presets() > 0 {
            assert!(st.request(Op::DeletePreset(0)));
        }
        for i in 0..n {
            assert!(st.add_preset(&range(&[b'A' + i])));
        }
        let mut r = R::new(st);
        r.app.open(Dest::RangePresets);
        r.tick();
        r.key(Key::Hash);
        assert_eq!(r.st.presets(), n + 1);
        r.key(Key::Menu); // its name
        assert_eq!(r.app.screen().name(), "Text entry", "{n} before it");
        r.key(Key::Menu);
        r.key(Key::Down);
        r.key(Key::Down);
        r.key(Key::Down);
        r.app.knob(1, r.t, &r.st); // its step
        r.write();
        for i in 0..n {
            let p = r.st.preset(i).unwrap();
            assert_eq!((p.name.as_bytes(), p.start, p.end, p.step), (&[b'A' + i][..], mhz(430), mhz(440), 10), "the user's own as it was, {n} before");
        }
        assert_eq!(r.st.preset(n).unwrap().step, 11);
    }
}

/// CHAN-12, MENU-23: # on the zones makes a new one and puts the selection on it. On the radio it stayed on the last of the
/// user's own, named as the new one, so SLOT and OK renamed that; with no zones it was on none at all.
#[test]
fn a_new_zone_is_the_one_selected() {
    for n in [0u16, 1, 3] {
        let st = FlashStore::mount(SimFlash::new(), NoData);
        while st.zones() > 0 {
            assert!(st.request(Op::DeleteZone(st.zones() - 1)));
        }
        for i in 0..n {
            assert!(st.add_zone(&[b'A' + i as u8], &ZoneCfg::default()));
        }
        let mut r = R::new(st);
        r.app.open(Dest::Zones);
        r.tick();
        r.key(Key::Hash);
        assert_eq!(r.st.zones(), n + 1);
        r.key(Key::Slot); // its editor
        assert_eq!(r.app.screen().name(), "Zone editor", "{n} before it");
        r.key(Key::Menu); // its name
        r.key(Key::Digit(5));
        r.key(Key::Menu);
        for i in 0..n {
            assert_eq!(r.st.zone_name(i).unwrap().as_bytes(), [b'A' + i as u8], "the user's own as it was");
        }
        assert_ne!(r.st.zone_name(n).unwrap().as_bytes(), std::format!("Zone {}", n + 1).as_bytes());
    }
}
