//! The boot picture (BOOT-20) through the App and a real store: what Console writes over the cable shows at power-on,
//! the menu offers it only while it is there, and a reset clears it.

use ferrite_app::chan::ChannelStore;
use ferrite_app::data::{DataWrite, NoData, Op};
use ferrite_app::screens::nav::Dest;
use ferrite_app::settings::{Settings, BOOT_CARD, BOOT_PICTURE};
use ferrite_app::App;
use ferrite_core::keys::Key;
use ferrite_core::msg::{Device, LiveAll};
use ferrite_core::{bootpic, layout, part};
use ferrite_store::sim::SimFlash;
use ferrite_store::{FlashStore, SECTOR};
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::panel::{H, W};

type Store = FlashStore<SimFlash, NoData>;

fn mount() -> Store {
    FlashStore::mount(SimFlash::new(), NoData)
}

fn px(x: i32, y: i32) -> u16 {
    (x as u16 & 31) << 11 | (y as u16 & 63) << 5 | (x + y) as u16 & 31
}

/// The header and the body, as Console makes them.
fn picture() -> Vec<u8> {
    let mut body = bootpic::head(W as u16, H as u16).to_vec();
    for y in 0..H {
        body.extend((0..W).flat_map(|x| px(x, y).to_le_bytes()));
    }
    let mut v = part::header(&bootpic::KIND, "", &body).to_vec();
    v.extend(body);
    v
}

fn erase(st: &Store) {
    for a in layout::BOOT_PICTURE.step_by(SECTOR as usize) {
        assert!(st.data().picture_write(DataWrite::Erase(a)));
    }
}

fn program(st: &Store, img: &[u8], from: usize) {
    for (i, c) in img.chunks(64).enumerate() {
        let mut bytes = [0u8; 64];
        bytes[..c.len()].copy_from_slice(c);
        let addr = layout::BOOT_PICTURE.start + (from + 64 * i) as u32;
        assert!(st.data().picture_write(DataWrite::Program { addr, len: c.len() as u8, bytes }));
    }
}

/// Console's order: every sector erased, the body, then the header.
fn send(st: &Store, img: &[u8]) {
    erase(st);
    program(st, &img[part::HEADER..], part::HEADER);
    program(st, &img[..part::HEADER], 0);
}

fn blank(st: &Store, at: u32, len: u32) -> bool {
    let mut b = vec![0u8; len as usize];
    st.data().data_read(at, &mut b) && b.iter().all(|&x| x == 0xFF)
}

struct R<'a> {
    app: App,
    st: &'a Store,
    t: u32,
    fb: FrameBuffer,
}

impl R<'_> {
    fn new(st: &Store, set: Settings) -> R<'_> {
        let alert = Box::leak(Box::new(ferrite_app::screens::alert::AlertInfo::NONE));
        let mut r = R { app: App::new(Box::leak(Box::new(set)), alert), st, t: 1000, fb: FrameBuffer::new() };
        r.app.power_on(true);
        r.app.redraw_all();
        r.pass();
        r
    }
    fn pass(&mut self) {
        self.t += 20;
        self.app.tick(self.t, &LiveAll::default(), self.st);
        self.app.render(&mut self.fb, &LiveAll::default(), &Device::default(), self.st);
    }
    fn tap(&mut self, k: Key) {
        self.app.key_down(k, self.t, self.st);
        self.pass();
        self.app.key_up(k, self.t, self.st);
        self.pass();
    }
    fn shows_picture(&self) -> bool {
        (0..H).all(|y| (0..W).all(|x| self.fb.at(x, y) == px(x, y)))
    }
}

fn picked() -> Settings {
    Settings { boot_card: BOOT_PICTURE, ..Settings::DEFAULT }
}

/// BOOT-20, BOOT-20.5: a picture written as Console does is on the screen, every pixel, and the store kept running.
#[test]
fn a_sent_picture_shows() {
    let st = mount();
    assert!(!st.data().boot_picture());
    send(&st, &picture());
    assert!(st.data().boot_picture(), "BOOT-20.2: found without a restart");
    assert_eq!(st.data().layout_found(), 0, "not an update");
    let r = R::new(&st, picked());
    assert!(r.app.picture_up() && r.shows_picture());
    for boot_card in [0, BOOT_CARD] {
        assert!(!R::new(&st, Settings { boot_card, ..Settings::DEFAULT }).app.picture_up(), "only when picked");
    }
}

/// What is wrong, and how the flash gets there.
type Case<'a> = (&'a str, &'a dyn Fn(&Store));

/// BOOT-20.1: no picture, one cut anywhere, one whose header was never written, the other model's shape and a damaged
/// one: skipped quietly, the first screen drawn at once, nothing said.
#[test]
fn a_missing_or_bad_picture_is_skipped() {
    let img = picture();
    let cases: [Case; 6] = [
        ("blank", &|_| {}),
        ("the body half written", &|st| {
            erase(st);
            program(st, &img[part::HEADER..img.len() / 2], part::HEADER);
        }),
        ("no header yet", &|st| {
            erase(st);
            program(st, &img[part::HEADER..], part::HEADER);
        }),
        ("half a header", &|st| {
            erase(st);
            program(st, &img[part::HEADER..], part::HEADER);
            program(st, &img[..16], 0);
        }),
        ("the other shape", &|st| {
            let mut body = img[part::HEADER..].to_vec();
            body[..bootpic::HEAD].copy_from_slice(&bootpic::head(H as u16, W as u16));
            let mut v = part::header(&bootpic::KIND, "", &body).to_vec();
            v.extend(body);
            send(st, &v);
        }),
        ("a damaged pixel", &|st| {
            send(st, &img);
            program(st, &[0], img.len() - 2); // the last pixel's low byte: not 0 before
        }),
    ];
    let st = mount();
    let home = R::new(&st, Settings::DEFAULT);
    for (what, write) in cases {
        let st = mount();
        write(&st);
        let r = R::new(&st, picked());
        assert!(!r.app.picture_up(), "{what}");
        assert!((0..H).all(|y| (0..W).all(|x| r.fb.at(x, y) == home.fb.at(x, y))), "{what}: home as ever");
    }
}

/// BOOT-20.2: 0 7 3 3 goes past Picture while none is stored, either way round, and says why. With one stored it is a choice like the others.
#[test]
fn picture_is_a_choice_only_while_one_is_stored() {
    let st = mount();
    for stored in [false, true] {
        if stored {
            send(&st, &picture());
        }
        let mut r = R::new(&st, Settings::DEFAULT);
        r.app.open(Dest::Sub(7, 3));
        r.pass();
        r.tap(Key::Down);
        r.tap(Key::Down);
        let mut seen = vec![r.app.settings().boot_card];
        let mut said = 0;
        for d in [1, 1, 1, -1, -1, -1] {
            r.app.knob(d, r.t, &st);
            r.pass();
            seen.push(r.app.settings().boot_card);
            said += r.app.toast_up() as u32;
            r.t += 5000; // the toast goes
            r.pass();
        }
        if stored {
            assert_eq!((seen, said), (vec![0, 1, 2, 0, 2, 1, 0], 0));
        } else {
            assert_eq!((seen, said), (vec![0, 1, 0, 1, 0, 1, 0], 2), "BOOT-20.2: never Picture, and why each time it is passed");
        }
    }
}

/// BOOT-14.3: the reset erases the picture; one cut part way leaves no more than the next reset clears; flash that
/// holds no picture of ours is left alone (stock's bytes there cost no erases).
#[test]
fn a_reset_clears_the_picture() {
    let st = mount();
    send(&st, &picture());
    assert!(st.data().request(Op::Wipe));
    assert!(!st.data().boot_picture());
    let used = layout::BOOT_PICTURE.end - layout::BOOT_PICTURE.start;
    assert!(blank(&st, layout::BOOT_PICTURE.start, used), "every byte gone");
    assert!(!R::new(&st, picked()).app.picture_up());

    let st = mount();
    program(&st, &[0x5A; 64], 4096);
    assert!(st.data().request(Op::Wipe));
    assert!(!blank(&st, layout::BOOT_PICTURE.start + 4096, 64), "not a picture: not erased");
}
