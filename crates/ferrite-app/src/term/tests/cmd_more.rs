//! The command line's answers at their edges (TERM-12, TERM-13): each refusal names what was wrong, and a few
//! answers that only a rare line reaches.

use super::*;
use std::format;

/// One command, run as typed: its answer's text, or the refusal's.
fn run<S: ChannelStore + Apply>(r: &mut Rig<S>, line: &str) -> Result<String, String> {
    let out = cmd::run(&mut r.app, &r.store, &r.dev, line.as_bytes(), false);
    while let Some(w) = r.app.pop_write() {
        r.store.apply(w);
    }
    match out {
        Ok(cmd::Done::Said(m)) => Ok(String::from_utf8_lossy(m.as_bytes()).into_owned()),
        Ok(cmd::Done::Nothing) => Ok(String::new()),
        Ok(_) => Ok("<more>".into()),
        Err(m) => Err(String::from_utf8_lossy(m.as_bytes()).into_owned()),
    }
}

/// TERM-12: refusals, each naming the field or command and what it takes.
#[test]
fn refusals_name_what_was_wrong() {
    let mut r = Rig::main();
    for (line, want) in [
        ("\"quoted\"", "a command first; help lists them"),
        ("ch 1 rx 99999", "rx: MHz from 0.15 to 1300, e.g. 146.52"),
        ("ch 1 name \"caf\u{e9}\"", "name: letters, digits and punctuation only"),
        ("ch 1 name \"seventeen chars xx\"", "name: 16 characters at most"),
        ("ch 1 skip maybe", "skip: on or off"),
        ("ch 1 skip \"on\"", "skip: on or off"),
        ("ch 1 reverse maybe", "reverse: on or off"),
        ("ch 1 reverse \"on\"", "reverse: on or off"),
        ("ch 1 power", "power: needs a value, e.g. power=..."),
        ("ch 1 squelch 12", "squelch: global, or 0 to 9"),
        ("ch 1 power=high skip", "ch: one field at a time"),
        ("ch 1 pos=none skip", "ch: one field at a time"),
        ("ch 1 \"A\" 146.52 \"B\"", "ch: a name in quotes goes right after the number"),
        ("zone 1", "zone 1: its name in quotes, e.g. zone 1 \"Repeaters\""),
        ("zone 1 \"Local\" \"Again\"", "zone: one name per zone"),
        ("zone 1 \"Local\" resume=99", "resume: radio, 1s to 10s, carrier or stop"),
        ("zone 1 \"Local\" dwell=999", "dwell: radio, or 1s to 254s"),
        ("preset 1 \"2 m\" 148 144", "preset: the end must be above the start"),
        ("preset 1 \"2 m\" 144 148 colour=red", "preset: no field colour; they are step, mode, bw, resume"),
        ("home 999", "home: channel 999 doesn't exist"),
        ("ui frobs", "ui, ui keys, ui status or ui radio"),
        ("key MENU sideways", "key NAME [long|down|up]: ui keys lists the names"),
        ("xb dance", "xb, xb start or xb stop: the crossband repeater"),
        // a bench build has the module commands, so it lists them instead (decision 151)
        ("gps now", if cfg!(feature = "bench") { "gps, gps query [0|1|2|4|6] (CAS06), gps nmea off|on (CAS03), gps standby N [quiet] (1-65535 s)" } else { "gps alone: query, nmea and standby need a bench build" }),
        ("clear zones", "clear channels N: deletes every channel"),
        ("set 0 5 5 3 this comment is far too long to fit in forty characters", "Comment: up to 40 characters (no #), or None"),
    ] {
        assert_eq!(run(&mut r, line), Err(want.into()), "{line}");
    }
}

/// TERM-12: `ch N` field values that only older dumps or rare lines carry: `bw=` (FM and NFM follow it, AM
/// stays AM), a quoted name, `hidden`; a channel without a name is saved and says so.
#[test]
fn rare_channel_fields() {
    let mut r = Rig::main();
    assert_eq!(run(&mut r, "ch 1 bw=wide"), Ok("Channel 1 saved".into()));
    assert_eq!(r.store.get(0).unwrap().cfg.mode, 0, "FM");
    assert_eq!(run(&mut r, "ch 1 bw=narrow"), Ok("Channel 1 saved".into()));
    assert_eq!(r.store.get(0).unwrap().cfg.mode, 1, "NFM");
    assert_eq!(run(&mut r, "ch 1 name \"Club\""), Ok("Channel 1 saved".into()));
    assert_eq!(r.store.get(0).unwrap().name(), b"Club");
    assert_eq!(run(&mut r, "ch 1 hidden"), Ok("Channel 1 saved".into()));
    assert!(r.store.get(0).unwrap().flags & crate::chan::FLAG_HIDDEN != 0);
    assert_eq!(run(&mut r, "ch 1 name \"\""), Ok("Channel 1 saved (no name)".into()));
    assert_eq!(run(&mut r, "ch 900 \"\" 146.52"), Ok("Channel 900 saved (no name)".into()));
    assert_eq!(run(&mut r, "ch 901 \"\" 146.52 pos=none"), Ok("Channel 901 saved (no name)".into()));
    assert_eq!(run(&mut r, "ch 1 zone=none"), Ok("Channel 1 saved (no name)".into()), "its name was cleared above");
    assert_eq!(r.store.get(0).unwrap().zone, NO_ZONE);
    // AM stays AM whatever bw= says
    assert_eq!(run(&mut r, "ch 902 \"Air\" 121.5 mode=AM bw=narrow"), Ok("Channel 902 saved".into()));
    assert_eq!(r.store.get(901).unwrap().cfg.mode, 2);
}

/// TERM-12: a preset's `bw=` from older dumps; the same zone or preset again is "unchanged".
#[test]
fn presets_and_zones_unchanged_and_bw() {
    let mut r = Rig::main();
    assert_eq!(run(&mut r, "preset 1 \"2 m\" 144 148 mode=FM bw=narrow"), Ok("Preset 1 saved".into()));
    assert_eq!(r.store.data().preset(0).unwrap().mode, 1);
    assert_eq!(run(&mut r, "preset 1 \"2 m\" 144 148 mode=FM bw=narrow"), Ok("Preset 1 unchanged".into()));
    let z = dump(&r.app, &r.store, &r.dev).into_iter().find(|l| l.starts_with("zone 1 ")).expect("zone 1 in the dump");
    assert_eq!(run(&mut r, &z), Ok("Zone 1 unchanged".into()), "{z}");
}

/// TERM-12: `home none` clears the home channel.
#[test]
fn home_none() {
    let mut r = Rig::main();
    assert_eq!(run(&mut r, "home 1"), Ok("Home channel: 1".into()));
    assert_eq!(run(&mut r, "home none"), Ok("No home channel".into()));
    assert_eq!(r.app.set.home_ch, None);
}

/// TERM-37: `key NAME down` and `up` press and let go apart.
#[test]
fn key_down_and_up() {
    let mut r = Rig::main();
    assert_eq!(run(&mut r, "key UP down"), Ok("key UP down".into()));
    assert_eq!(run(&mut r, "key UP up"), Ok("key UP up".into()));
}

/// XB-20: `xb start` refused while a screen that can't be left is up.
#[test]
fn xb_start_refused_on_a_modal_screen() {
    let mut r = Rig::main();
    r.app.open(crate::screens::nav::Dest::PowerOff);
    assert!(r.app.screen().modal(), "{:?}", r.app.screen());
    let e = run(&mut r, "xb start").unwrap_err();
    assert!(e.starts_with("xb start: not now: the radio shows "), "{e}");
}

/// XB-21: `xb` reports the direction and the output side's transmit frequency.
#[test]
fn xb_reports_one_way_direction_and_transmit_frequency() {
    let mut r = Rig::main();
    r.app.radio.tx_built = true;
    r.app.set.set_region(Some(ferrite_core::txplan::Region::Us));
    r.app.slots[0].vfo = 14_652_000;
    r.app.slots[1].vfo = 44_348_750;
    r.app.slots[0].cfg.split = true;
    r.app.slots[0].cfg.offset = 14_510_000;
    r.app.slots[1].cfg.offset = -500_000;

    for (dir, path) in [(1, "A RX 146.52000 -> B TX 438.48750"), (2, "B RX 443.48750 -> A TX 145.10000")] {
        r.app.set.xb.set_dir(dir);
        assert_eq!(run(&mut r, "xb"), Ok(format!("Crossband: off ({path})")));
        assert_eq!(run(&mut r, "xb start"), Ok(format!("Crossband started: {path}")));
        assert_eq!(run(&mut r, "xb"), Ok(format!("Crossband: running, {path}, started by cmd:term")));
        assert_eq!(run(&mut r, "xb stop"), Ok("Crossband stopped".into()));
    }
    r.app.set.xb.set_dir(0);
    assert_eq!(run(&mut r, "xb"), Ok("Crossband: off (A 146.52000 <-> B 443.48750)".into()));
}

/// TERM-12: the settings changed list says when everything is at its default.
#[test]
fn changed_list_all_defaults() {
    let r = Rig::main();
    let mut l = cmd::Line::new();
    assert!(cmd::list_line(&r.app, &r.store, &r.dev, &r.live, cmd::List::Changed, 0, &mut l));
    let first = String::from_utf8_lossy(l.as_bytes()).into_owned();
    // a fresh radio's settings may differ from the defaults (the sample's): either a setting or the note
    assert!(first.starts_with("set ") || first == "All settings are at their defaults.", "{first}");
}

/// TERM-35: a slot on a channel the store no longer has shows its number alone.
#[test]
fn slot_line_gone_channel_and_scanning() {
    let mut r = Rig::main();
    let c = r.store.get(9).unwrap();
    r.app.set_channel_rec(0, c);
    r.store.apply(ChanWrite::Delete(9));
    let mut l = cmd::Line::new();
    cmd::slot_line(&r.app, &r.store, 0, &mut l);
    let s = String::from_utf8_lossy(l.as_bytes()).into_owned();
    assert!(s.starts_with("A* ch 10 "), "{s}");
}

/// Every line `choices` answers with.
fn choices<S: ChannelStore + Apply>(r: &mut Rig<S>, p: &str) -> Vec<String> {
    let l = match cmd::run(&mut r.app, &r.store, &r.dev, format!("choices {p}").as_bytes(), false) {
        Ok(cmd::Done::List(l)) => l,
        r => panic!("{p}: {:?}", r.map(|_| ()).map_err(|m| String::from_utf8_lossy(m.as_bytes()).into_owned())),
    };
    let mut b = cmd::Line::new();
    (0..400).map_while(|i| cmd::list_line(&r.app, &r.store, &r.dev, &r.live, l, i, &mut b).then(|| String::from_utf8_lossy(b.as_bytes()).into_owned())).collect()
}

/// TERM-55 (ferrite#816): `choices` lists exactly the values the knob reaches, for every setting, in the states that
/// change a list (Tracker, a custom path, a boot text of the owner's), with the one in use marked; and nothing on
/// the radio is changed, sent or written by asking.
#[test]
fn choices_are_what_the_knob_reaches() {
    use crate::screens::groups;
    for state in 0..3 {
        let mut r = Rig::main();
        r.app.has_picture = true; // BOOT-20.2: the knob goes past Picture without one
        match state {
            1 => r.app.set_aprs_select(1),
            2 => {
                r.app.set_aprs_custom_path(b"WIDE2-2");
                r.app.set.pon_text.set(b"HELLO");
            }
            _ => {}
        }
        while r.app.pop_cmd().is_some() {}
        while r.app.pop_write().is_some() {}
        let mut listed = 0;
        for p in groups::settable() {
            let path: Vec<String> = core::iter::once(0u8).chain(p.iter().copied()).map(|x| format!("{x}")).collect();
            let path = path.join(" ");
            if super::super::blocked(p) {
                assert!(run(&mut r, &format!("choices {path}")).is_err(), "{path}: changes only on the radio");
                continue;
            }
            let set = *r.app.set;
            let got = choices(&mut r, &path);
            assert!(*r.app.set == set && r.app.pop_cmd().is_none() && r.app.pop_write().is_none(), "{path}: asking changed something");
            let text = |r: &Rig<_>| {
                let mut b = Buf::<24>::new();
                groups::wired(&r.app, &r.dev, p, &mut b);
                String::from_utf8_lossy(b.as_bytes()).into_owned()
            };
            assert!(got[0].starts_with(&format!("{path} ")) && got[0].ends_with(&format!(": {}", text(&r))), "{path}: {}", got[0]);
            if groups::typed(p).is_some() {
                assert!(got.len() == 2 && got[1].starts_with("typed: "), "{path}: {got:?}");
                continue;
            }
            assert_eq!(got[1..].iter().filter(|l| l.starts_with("* ")).count(), 1, "{path}: the one in use: {got:?}");
            let mut want = std::collections::BTreeSet::new();
            for d in [1, -1] {
                for _ in 0..80 {
                    want.insert(text(&r).replace("Auto: on", "Auto"));
                    groups::change(&mut r.app, p, d);
                }
            }
            if groups::refusal(&r.app, p).is_none() {
                let have: std::collections::BTreeSet<_> = got[1..].iter().map(|l| String::from(&l[2..])).collect();
                assert_eq!(have, want, "{path}");
                assert_eq!(have.len(), got.len() - 1, "{path}: a value twice");
            }
            listed += 1;
            while r.app.pop_cmd().is_some() {}
            while r.app.pop_write().is_some() {}
            // as it was, for the next
            r = Rig::main();
            r.app.has_picture = true;
            match state {
                1 => r.app.set_aprs_select(1),
                2 => {
                    r.app.set_aprs_custom_path(b"WIDE2-2");
                    r.app.set.pon_text.set(b"HELLO");
                }
                _ => {}
            }
            while r.app.pop_cmd().is_some() {}
            while r.app.pop_write().is_some() {}
        }
        assert!(listed > 90, "{listed}");
    }
}

/// TERM-55: a page, a setting changed only on the radio and a number that isn't one are refused; asking is a read
/// (TERM-25).
#[test]
fn choices_refusals() {
    let mut r = Rig::main();
    for p in ["0 5 1", "0 9 3 1", "0 9 4", "0 8 8 5"] {
        assert!(run(&mut r, &format!("choices {p}")).unwrap_err().contains("not a setting changed from here"), "{p}");
    }
    assert!(run(&mut r, "choices").is_err() && run(&mut r, "choices 0 7 1 9").is_err());
    assert!(!cmd::writes(b"choices 0 7 1 1"));
}

/// TERM-55 (ferrite#816): `set` with a value the setting doesn't have says what it can be and touches nothing: it
/// stepped the live setting through every value, each sent to the radio.
#[test]
fn a_wrong_value_changes_nothing() {
    use crate::screens::groups;
    for p in groups::settable().filter(|p| !super::super::blocked(p) && groups::typed(p).is_none()) {
        let mut r = Rig::main();
        while r.app.pop_cmd().is_some() {}
        while r.app.pop_write().is_some() {}
        let set = *r.app.set;
        let path: Vec<String> = p.iter().map(|x| format!("{x}")).collect();
        assert!(run(&mut r, &format!("set 0 {} ?", path.join(" "))).is_err(), "{p:?}");
        assert!(*r.app.set == set && r.app.pop_cmd().is_none() && r.app.pop_write().is_none(), "{p:?}: changed by a wrong value");
    }
}
