//! An update never loses what a radio holds (UPD-11, UPD-12): the flash each release since 0.8.0 left behind, written
//! by that release's own code with something in every place (`upgrade/images/`, made by `tools/upgrade_image.py`),
//! mounted by today's, and everything in it compared with what that release read back. What an update dropped or
//! moved on purpose is listed in [`ON_PURPOSE`], and an entry nothing needs any more fails too. The same for the
//! two other ways old settings come back: the settings record over the link, and the terminal's `dump`.
//!
//! Failing after a change to a record: the change loses something on radios out there. Keep the record's length and
//! read the old form, or, if it is meant, add it to [`ON_PURPOSE`] with the decision and tell it in the release notes.

#[path = "upgrade/fill.rs"]
#[allow(dead_code)]
mod fill;

use ferrite_app::chan::{ChanWrite, ChannelStore};
use ferrite_app::data::NoData;
use ferrite_app::link::Session;
use ferrite_app::term::{Sink, Term};
use ferrite_app::App;
use ferrite_core::link::{self as wire, msg, what};
use ferrite_core::msg::{Device, LiveAll};
use ferrite_store::io::Flash;
use ferrite_store::sim::SimFlash;
use ferrite_store::store::Mounted;
use ferrite_store::{FlashStore, Nor, PAGE, SECTOR};
use fill::Store;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

type Version = (u32, u32, u32);
/// `settings.brightness`: `9`, every value by its place in the JSON.
type Flat = BTreeMap<String, Value>;

/// Changed by an update on purpose: from releases up to this one, the values whose place starts so, what they are
/// now (None: gone), and why.
const ON_PURPOSE: [(Version, &str, Option<&str>, &str); 4] = [
    ((0, 9, 4), "settings.sq_chip", None, "the 0 9 5 of before 0.9.5: Software squelch is everyone's default since (SQL-18)"),
    ((0, 9, 12), "settings.term_colour", None, "Terminal colour went with the VT100 terminal (decision 570)"),
    ((0, 9, 13), "heard.", None, "a stored station keeps its symbol: Heard is cleared once (APRS-3.3, 0.9.14's notes, ferrite#593)"),
    ((0, 9, 11), "pictures.1.", None, "slot 1 is a second picture to send, one received is kept (decision 558)"),
];

/// Settings that were a bool and hold a number since: an older release's off and on are 0 and 1 (its byte is the same).
const WAS_BOOL: [&str; 2] = ["settings.tracker", "settings.boot_card"]; // 0.9.19, APRS-29.2; 0.9.20, BOOT-20.2

/// Settings under another name in the menu now: the old one, today's.
const RENAMED: [(&str, &str); 12] = [
    ("Channel display", "Channel shows"),
    ("Coordinate format", "Coordinates"),
    ("First digit delay", "Start delay"),
    ("GPS during RX/TX", "GPS off during"),
    ("Home layout", "Layout"),
    ("KISS TNC", "KISS port"),
    ("Keypad light", "Key light"),
    ("Mic gain", "Radio mic"),
    ("Power-on message", "Power-on text"),
    ("TX level", "Deviation"),
    ("Tail elimination", "Tail removal"),
    ("Wake screen on", "Wake on"),
];
/// Values in other words now: `value # name` then, and today's (None: the setting is gone, [`ON_PURPOSE`]).
const REWORDED: [(&str, Option<&str>); 2] = [("Off on both # GPS during RX/TX", Some("Both # GPS off during")), ("On # Terminal colour", None)];

/// These tests are the RT-950 Pro's (both its UIs): the RM-08 has no release to update from.
fn applies() -> bool {
    ferrite_core::model::MODEL.id != 2
}

fn dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrade/images")
}

struct Image {
    name: String,
    version: Version,
    flash: SimFlash,
    holds: Value,
}

/// Every release's image, oldest first.
fn images() -> Vec<Image> {
    let mut v: Vec<Image> = std::fs::read_dir(dir())
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().into_string().unwrap().strip_suffix(".json").map(String::from))
        .map(|name| {
            let n: Vec<u32> = name[1..].split('.').map(|x| x.parse().unwrap()).collect();
            let holds = serde_json::from_str(&std::fs::read_to_string(dir().join(format!("{name}.json"))).unwrap()).unwrap();
            let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&std::fs::read(dir().join(format!("{name}.flash.z"))).unwrap()).unwrap();
            let mut f = SimFlash::new();
            for s in raw.chunks(4 + SECTOR as usize) {
                let at = u32::from_le_bytes(s[..4].try_into().unwrap());
                for (i, p) in s[4..].chunks(PAGE as usize).enumerate() {
                    f.start_program(at + PAGE * i as u32, p).unwrap();
                }
            }
            f.ops = 0;
            Image { name, version: (n[0], n[1], n[2]), flash: f, holds }
        })
        .collect();
    v.sort_by_key(|i| i.version);
    assert!(v.len() >= 23, "every release from 0.8.0 to 0.9.18, and those since");
    v
}

/// `f` on every image, on all the processors.
fn each(f: impl Fn(&Image) -> Vec<String> + Sync) {
    if !applies() {
        return;
    }
    let (list, bad) = (Mutex::new(images()), Mutex::new(Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
            s.spawn(|| loop {
                let Some(i) = list.lock().unwrap().pop() else { return };
                let r = f(&i);
                bad.lock().unwrap().extend(r.into_iter().map(|x| format!("{}: {x}", i.name)));
            });
        }
    });
    let mut bad = bad.into_inner().unwrap();
    bad.sort();
    assert!(bad.is_empty(), "{} lost or changed:\n{}", bad.len(), bad[..bad.len().min(60)].join("\n"));
}

fn flat(v: &Value) -> Flat {
    fn go(v: &Value, at: String, out: &mut Flat) {
        let sub = |k: &str| if at.is_empty() { k.to_string() } else { format!("{at}.{k}") };
        match v {
            Value::Object(m) if !m.is_empty() => m.iter().for_each(|(k, x)| go(x, sub(k), out)),
            Value::Array(a) if !a.is_empty() => a.iter().enumerate().for_each(|(k, x)| go(x, sub(&k.to_string()), out)),
            _ => _ = out.insert(at, v.clone()),
        }
    }
    let mut out = Flat::new();
    go(v, String::new(), &mut out);
    out
}

fn mount(f: SimFlash) -> Store {
    FlashStore::mount(f, NoData)
}

/// Everything in `s`, and its dump's lines.
fn read(s: &Store) -> (Flat, Vec<String>) {
    let (o, mut a) = fill::read(s);
    (flat(&serde_json::from_str(&o.json()).unwrap()), dump(s, &mut a))
}

fn dump(s: &Store, a: &mut App) -> Vec<String> {
    fill::dump(s, a).iter().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect()
}

/// What `i` held and `now` doesn't as it was, less what [`ON_PURPOSE`] says; the entries used go into `used`.
fn lost(i: &Image, now: &Flat, used: &mut BTreeSet<usize>) -> Vec<String> {
    let mut held = i.holds.clone();
    let m = held.as_object_mut().unwrap();
    m.remove("dump");
    m.remove("factory");
    m.remove("link");
    differs(i, &flat(&held), now, used)
}

fn differs(i: &Image, was: &Flat, now: &Flat, used: &mut BTreeSet<usize>) -> Vec<String> {
    let mut v = Vec::new();
    for (k, w) in was {
        let n = now.get(k);
        let number = w.as_bool().filter(|_| WAS_BOOL.contains(&k.as_str())).map(|b| Value::from(b as u8));
        let w = number.as_ref().unwrap_or(w);
        if n == Some(w) {
            continue;
        }
        let told = ON_PURPOSE.iter().position(|(last, at, to, _)| i.version <= *last && k.starts_with(at) && n.map(|x| x.to_string()) == to.map(String::from));
        match told {
            Some(e) => _ = used.insert(e),
            None => v.push(format!("{k}: {w} -> {}", n.map_or("(gone)".into(), |x| x.to_string()))),
        }
    }
    v
}

#[test]
fn every_release_since_0_8_0_keeps_everything() {
    let used = Mutex::new(BTreeSet::new());
    each(|i| {
        let s = mount(i.flash.clone());
        if s.mounted() != Mounted::Ok {
            return vec![format!("mounts {:?}", s.mounted())];
        }
        let now = read(&s).0;
        let mut u = BTreeSet::new();
        let mut v = lost(i, &now, &mut u);
        used.lock().unwrap().extend(u);
        // INST-6, UPD-11: a second power-on finds nothing left to do, and the same
        let mut f = s.into_parts().0;
        f.ops = 0;
        let s = mount(f.clone());
        if read(&s).0 != now {
            v.push("the second power-on reads something else".into());
        }
        let g = s.into_parts().0;
        if g.ops != 0 || g.mem != f.mem {
            v.push(format!("the second power-on writes ({} operations)", g.ops));
        }
        v
    });
    let used = used.into_inner().unwrap();
    if applies() {
        let idle: Vec<_> = ON_PURPOSE.iter().enumerate().filter(|(e, _)| !used.contains(e)).map(|(_, x)| x).collect();
        assert!(idle.is_empty(), "nothing needs these any more: {idle:?}");
    }
}

/// A setting in the dump by its menu name: `set 0 7 1 Dark # Theme` is (`0 7 1`, `Dark`, `Theme`). The path is the
/// words of one digit.
fn setting(l: &str) -> Option<(String, String, String)> {
    let (l, name) = l.strip_prefix("set ")?.rsplit_once(" # ")?;
    let w: Vec<&str> = l.split(' ').collect();
    // a value may start with a digit of its own ("5"): the path is matched against today's by the caller
    let n = w.iter().take(4).take_while(|x| x.len() == 1 && x.as_bytes()[0].is_ascii_digit()).count().min(w.len() - 1);
    Some((w[..n].join(" "), w[n..].join(" "), name.into()))
}

/// `i`'s dump, line by line.
fn lines(i: &Image) -> Vec<&str> {
    let d = i.holds["dump"].as_object().unwrap();
    (0..d.len()).map(|n| d[&n.to_string()].as_str().unwrap()).collect()
}

/// The lines of `i`'s dump `now` doesn't have as they read, each with today's: a setting by its menu name and value
/// (or as [`RENAMED`] and [`REWORDED`] say), wherever its number went (MENU-6.1), any other line whole.
fn words(i: &Image, now: &[String]) -> Vec<(String, String)> {
    let settings: Vec<_> = now.iter().filter_map(|l| setting(l)).collect();
    let mut v = Vec::new();
    for l in lines(i) {
        let ok = match setting(l) {
            Some((path, value, name)) => {
                let was = format!("{value} # {name}");
                let to = REWORDED.iter().find(|x| x.0 == was).map(|x| x.1);
                let name = RENAMED.iter().find(|x| x.0 == name).map_or(name, |x| x.1.into());
                match settings.iter().find(|x| x.0 == path && x.2 == name) {
                    _ if to == Some(None) => true,
                    Some(x) if to.is_none() => x.1 == value,
                    _ => settings.iter().any(|x| Some(Some(format!("{} # {}", x.1, x.2).as_str())) == to || (to.is_none() && x.1 == value && x.2 == name)),
                }
            }
            None => now.iter().any(|n| n == l),
        };
        if !ok {
            v.push((l.into(), format!("{:?}", now.iter().find(|n| n.split(' ').take(4).eq(l.split(' ').take(4))))));
        }
    }
    v
}

/// The words the user sees: every setting, channel, zone and preset of the terminal's `dump` reads the same.
#[test]
fn every_value_reads_the_same_words() {
    each(|i| words(i, &read(&mount(i.flash.clone())).1).into_iter().map(|(l, n)| format!("{l} (now {n})")).collect());
}

fn record(v: &Value) -> Vec<u8> {
    let hex = v["record"].as_str().unwrap();
    (0..hex.len()).step_by(2).map(|k| u8::from_str_radix(&hex[k..k + 2], 16).unwrap()).collect()
}

/// A radio nobody changed: the settings it saved at that release's defaults load as they were, whatever today's
/// defaults are.
#[test]
fn a_radio_left_at_the_defaults_keeps_that_releases() {
    each(|i| {
        let f = Flash::new(mount(SimFlash::new()).into_parts().0);
        ferrite_store::settings::save(&f, &record(&i.holds["factory"])).unwrap();
        let now = read(&mount(f.into_inner())).0;
        let was: Flat = flat(&i.holds["factory"]).into_iter().filter(|(k, _)| k.starts_with("settings.")).collect();
        let mut v = differs(i, &was, &now, &mut BTreeSet::new());
        if i.version < (0, 9, 6) {
            // VOX-15.1, decision 436: a Mic gain left at the old default goes to the new one, once
            let moved = v.iter().position(|l| l == "settings.mic_gain: 5 -> 8").expect("moved to 8");
            v.remove(moved);
        }
        v
    });
}

/// A settings backup made over the link by that release's radio, written back to a blank radio of today's: all but
/// the settings that stay the radio's own (LINK-5).
#[test]
fn a_settings_backup_of_every_release_goes_back() {
    each(|i| {
        let s = mount(SimFlash::new());
        let mut a = fill::read(&s).1;
        let mut link = Session::new(true);
        let rec = record(&i.holds["link"]);
        for (n, part) in rec.chunks(100).enumerate() {
            let mut p = vec![what::SETTINGS, 0, 0];
            p.extend_from_slice(&(100 * n as u16).to_le_bytes());
            p.extend_from_slice(&(rec.len() as u16).to_le_bytes());
            p.extend_from_slice(part);
            let mut w = [0u8; wire::MAX_WIRE];
            let len = wire::build(msg::WRITE, n as u8, &p, &mut w).unwrap();
            let now = 1000 + 100 * n as u32;
            w[..len].iter().for_each(|&b| link.feed(b, now));
            let mut out = Wire(Vec::new());
            for k in 0..4 {
                link.poll(&mut a, &s, &Device::default(), &LiveAll::default(), now + 10 * k, &mut out);
            }
            let k = out.0.len().saturating_sub(1);
            let status = wire::parse(&mut out.0[..k]).ok().map(|f| f.payload[0]);
            if status != Some(0) {
                return vec![format!("the settings record is refused: {status:?}")];
            }
        }
        assert!(s.flush(&a));
        let now = read(&mount(s.into_parts().0)).0;
        let own = ["region", "extend_tx", "extend_warned", "pin", "setup_done", "cable_port", "kiss_port"];
        let was: Flat = flat(&i.holds).into_iter().filter(|(k, _)| k.strip_prefix("settings.").is_some_and(|k| !own.iter().any(|o| k.starts_with(o)))).collect();
        differs(i, &was, &now, &mut BTreeSet::new())
    });
}

/// The text `dump` gave on that release, kept in a file and pasted into today's `load` on a blank radio (TERM-13).
#[test]
fn a_dump_of_every_release_loads() {
    each(|i| {
        let s = mount(SimFlash::new());
        s.set_deferred(true);
        let (mut a, mut term, mut out, mut now) = (fill::read(&s).1, Term::new(), Wire(Vec::new()), 1000);
        let mut text = String::from("\r\r:load\r");
        lines(i).iter().for_each(|l| text += &format!("{l}\r\n"));
        let mut poll = |a: &mut App, term: &mut Term| {
            now += 10;
            a.tick(now, &LiveAll::default(), &s);
            term.poll(a, &s, &Device::default(), &LiveAll::default(), now, &mut out);
            while let Some(w) = a.pop_write() {
                assert!(s.apply(w));
            }
            while let Some(j) = s.next_job() {
                assert!(s.run(j));
            }
            now
        };
        for &c in text.as_bytes() {
            while !term.ready() {
                poll(&mut a, &mut term);
            }
            let now = poll(&mut a, &mut term);
            term.feed(&mut a, c, now, &s, &Device::default(), &LiveAll::default());
        }
        (0..20).for_each(|_| _ = poll(&mut a, &mut term));
        let now = dump(&s, &mut a);
        let said = String::from_utf8_lossy(&out.0).to_string();
        if said.contains("not in this build") {
            return vec![]; // without `line-cmds` (this crate's tests alone): the whole workspace's run has it
        }
        // Settings go by number in a dump, and numbers may move until 1.0.0 (MENU-6.1): those still at theirs. The
        // region and callsign are set on the radio (the comments, and what needs them: SAME, CW ID).
        let here = |l: &str| setting(l).is_none_or(|(path, _, name)| now.iter().filter_map(|n| setting(n)).any(|n| n.0 == path && n.2 == name));
        // And what `load` refuses from its own release's `dump` too: words that aren't ASCII, a power-on text of one's
        // own, pager decode while KISS has the modem.
        let skip = |l: &str| l.starts_with('#') || !l.is_ascii() || ["SAME", "CW ID", "Power-on text", "Decode"].iter().any(|n| l.ends_with(&format!("# {n}")));
        words(i, &now).into_iter().filter(|(l, _)| here(l) && !skip(l)).map(|(l, n)| format!("{l} (now {n})")).collect()
    });
}

/// The power goes at each step of `work` on `f`; `check` gets the chip as the next power-on finds it. Every step
/// up to 40, then spread to about `most` of them. The count of steps.
fn cut_everywhere(f: &SimFlash, most: u64, work: impl Fn(SimFlash) -> SimFlash, mut check: impl FnMut(u64, SimFlash)) -> u64 {
    let mut f = f.clone();
    (f.ops, f.cut_at) = (0, None);
    let n = work(f.clone()).ops;
    let every = (n / most).max(1);
    for k in (1..=n).filter(|k| *k < 40.min(most) || k % every == 0 || n - k < 4) {
        let mut g = f.clone();
        g.seed(k + 1);
        g.cut_at = Some(k);
        let mut g = work(g);
        assert!(g.dead, "cut at {k} of {n}");
        g.power_on();
        check(k, g);
    }
    n
}

/// Power cuts through what the first power-on after the update writes: the next one finds the same.
#[test]
fn a_power_cut_in_the_first_start_loses_nothing() {
    each(|i| {
        let now = read(&mount(i.flash.clone())).0;
        let mut v = Vec::new();
        cut_everywhere(&i.flash, 40, |f| mount(f).into_parts().0, |k, f| {
            let again = read(&mount(f)).0;
            if again != now {
                v.push(format!("cut at {k}: {:?}", differs(i, &now, &again, &mut BTreeSet::new()).first()));
            }
        });
        v
    });
}

/// The first changes after the update (a setting, then a channel's name), the power cut through each: the change is
/// made or not, and everything else is as the update found it.
#[test]
fn a_power_cut_in_the_first_change_loses_nothing() {
    let setting = |f: SimFlash| {
        let s = mount(f);
        let mut a = fill::read(&s).1;
        a.settings_mut().brightness = 5;
        s.flush(&a);
        s.into_parts().0
    };
    let channel = |f: SimFlash| {
        let s = mount(f);
        if let Some(mut c) = s.get(100) {
            c.set_name(b"New name");
            s.apply(ChanWrite::Put { ch: c, from: Some(100) });
        }
        s.into_parts().0
    };
    type Work<'a> = (&'a str, &'a (dyn Fn(SimFlash) -> SimFlash + Sync));
    let works: [Work; 2] = [("settings.brightness", &setting), ("channels.100.name", &channel)];
    each(|i| {
        // from the second start on (the first is the test above)
        let f = mount(i.flash.clone()).into_parts().0;
        let was = read(&mount(f.clone())).0;
        let mut v = Vec::new();
        for (place, work) in works {
            let done = read(&mount(work(f.clone()))).0;
            assert!(done.get(place) != was.get(place) && done.len() == was.len(), "{place} changed");
            let only = |x: &Flat, y: &Flat| x.iter().all(|(k, w)| k == place || y.get(k) == Some(w));
            assert!(only(&was, &done), "{}: only {place} changed: {:?}", i.name, differs(i, &was, &done, &mut BTreeSet::new()));
            cut_everywhere(&f, 24, work, |k, g| {
                let now = read(&mount(g)).0;
                if now != was && now != done {
                    v.push(format!("{place} cut at {k}: {:?}", differs(i, &was, &now, &mut BTreeSet::new())));
                }
            });
        }
        v
    });
}

struct Wire(Vec<u8>);
impl Sink for Wire {
    fn room(&self) -> usize {
        1 << 16
    }
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}
