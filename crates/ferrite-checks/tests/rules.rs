//! The manual's code-review rules, checked on the sources, assets and build structure (`docs/test-plan.md`
//! counts a rule as automated when its ID is in a test's doc comment). Each check is about structure, not
//! behaviour: what may touch what, what is compiled in, what ships. Behaviour is tested in the crates and the
//! simulator; the radio and the bench confirm the hardware.

use ferrite_checks::{code, files_using, hex_literals, root, rs_files, walk};
use std::collections::BTreeSet;

fn set(v: Vec<String>) -> BTreeSet<String> {
    v.into_iter().collect()
}

/// The Radio task's module directory: an `allowed` entry ending in `/` covers every file under it.
const RADIO: &str = "firmware/src/tasks/radio/";
/// The boards, one file per radio (`ferrite_core::model`).
const BOARD: &str = "firmware/src/board/";

fn only(found: Vec<String>, allowed: &[&str], what: &str) {
    let ok = |f: &str| allowed.iter().any(|a| if a.ends_with('/') { f.starts_with(a) } else { f == *a });
    let extra: Vec<_> = set(found).into_iter().filter(|f| !ok(f)).collect();
    assert!(extra.is_empty(), "{what}: only {allowed:?} may, but also {extra:?}");
}

/// GOAL-3, SAFE-10, TX-17, KISS-3, APRS-7: one owner per chip. Only the Radio task (`tasks/radio/`) uses the
/// BK4829 driver and the PA drive (`hal::pa`), so every transmission, whether PTT, VOX, DTMF, APRS, KISS or a
/// remote key, has to ask it; only the UI task and its display driver use the ST7789.
#[test]
fn one_owner_per_chip() {
    only(files_using("firmware/src", "bk4829"), &[RADIO], "the BK4829 driver");
    only(files_using("firmware/src", "pa::"), &[RADIO], "the PA drive (hal::pa)");
    only(
        files_using("firmware/src", "st7789"),
        &["firmware/src/display.rs", "firmware/src/bus.rs", "firmware/src/tasks/ui.rs", "firmware/src/tasks/ui_hiram.rs"],
        "the ST7789 display driver",
    );
    only(files_using("firmware/src", "display::"), &["firmware/src/tasks/ui.rs", "firmware/src/tasks/ui_hiram.rs"], "the display");
    // The tasks that ask for transmissions (APRS, KISS over the link, the UI) never reach the radio's chips.
    for t in ["firmware/src/tasks/aprs.rs", "firmware/src/tasks/link.rs", "firmware/src/tasks/ui.rs", "firmware/src/tasks/ui_hiram.rs"] {
        let c = code(&root().join(t));
        assert!(!c.contains("bk4829") && !c.contains("pa::set"), "{t} must ask the Radio task to transmit");
    }
}

/// GOAL-8, INST-1, UPD-10 (with SAFE-3): Ferrite never writes MCU flash or the option bytes and has no update
/// code: nothing in the firmware or the crates names the flash controller's unlock keys or its write registers
/// (unlock, option-byte unlock, control and address, banks 1 and 2). Reading the option bytes and the flash
/// status (the boot report, `:mem`) is fine. Updates go through the stock bootloader.
#[test]
fn no_mcu_flash_writes() {
    const BANNED: [(u64, &str); 9] = [
        (0x4567_0123, "flash unlock key 1"),
        (0xCDEF_89AB, "flash unlock key 2"),
        (0x4002_2004, "FLASH_UNLOCK"),
        (0x4002_2008, "FLASH_USD_UNLOCK"),
        (0x4002_2010, "FLASH_CTRL"),
        (0x4002_2014, "FLASH_ADDR"),
        (0x4002_2044, "FLASH_UNLOCK2"),
        (0x4002_2050, "FLASH_CTRL2"),
        (0x4002_2054, "FLASH_ADDR2"),
    ];
    let r = root();
    let mut files = rs_files("firmware/src");
    files.extend(rs_files("crates"));
    for p in files {
        if p.starts_with(r.join("crates/ferrite-checks")) {
            continue;
        }
        for v in hex_literals(&code(&p)) {
            if let Some((_, name)) = BANNED.iter().find(|(b, _)| *b == v) {
                panic!("{} names {name} (0x{v:08X}): Ferrite never writes MCU flash", p.strip_prefix(&r).unwrap().display());
            }
        }
    }
    // No update code: the firmware has no module or task for it.
    assert!(files_using("firmware/src", "fn write_flash").is_empty() && files_using("firmware/src", "fn program").is_empty());
}

/// GOAL-2: receive never depends on transmit code. Transmit is the firmware's `tx` cargo feature, which is what
/// turns on the BK4829 driver's own `tx` feature (directly and through `ferrite-radio`'s, which only forwards it
/// and is no default); nothing else enables the driver's transmit code, so a build without it has no transmit
/// code at all. `ferrite-radio`'s host tests enable its `tx` as a dev-dependency, which never reaches `cargo fw`.
#[test]
fn transmit_is_a_feature() {
    let section = |manifest: &str| {
        let m = std::fs::read_to_string(root().join(manifest)).unwrap();
        m.split("[features]").nth(1).and_then(|s| s.split("\n[").next()).unwrap_or("").to_string()
    };
    let fw = section("firmware/Cargo.toml");
    assert!(fw.contains("tx = [\"bk4829/tx\", \"ferrite-radio/tx\"]"), "the firmware's tx feature enables bk4829/tx");
    let radio = section("crates/ferrite-radio/Cargo.toml");
    assert!(radio.contains("tx = [\"bk4829/tx\"]"), "ferrite-radio's tx only forwards the driver's");
    for f in [&fw, &radio] {
        assert!(!f.lines().any(|l| l.trim_start().starts_with("default") && l.contains("tx")), "tx is not a default");
    }
    // No other manifest switches the driver's transmit code on.
    let mut others = Vec::new();
    walk(&root(), &mut |p| {
        if p.file_name().is_some_and(|n| n == "Cargo.toml")
            && !p.ends_with("firmware/Cargo.toml")
            && !p.ends_with("crates/ferrite-radio/Cargo.toml")
            && std::fs::read_to_string(p).unwrap_or_default().contains("bk4829/tx")
        {
            others.push(p.display().to_string());
        }
    });
    assert!(others.is_empty(), "only the firmware's tx feature may enable bk4829/tx: {others:?}");
}

/// TERM-38 (decision 151): the bench commands are the `bench` cargo feature, never a default. The firmware's
/// `bringup` and `tx-bench` turn it on and its plain `tx` doesn't, so the receive and tx images a user installs have
/// none of it; no other manifest turns it on but by forwarding a `bench` feature of its own (the sims' is off), and
/// the transmit test generators, the readable memory map and the TMR5 bit clock are compiled out without it.
#[test]
fn bench_is_a_feature() {
    let section = |manifest: &str| {
        let m = std::fs::read_to_string(root().join(manifest)).unwrap();
        m.split("[features]").nth(1).and_then(|s| s.split("\n[").next()).unwrap_or("").to_string()
    };
    let fw = section("firmware/Cargo.toml");
    let line = |name: &str| fw.lines().find(|l| l.starts_with(&format!("{name} = "))).unwrap_or_default().to_string();
    assert!(line("tx-bench").contains("\"bench\"") && line("bringup").contains("\"bench\""), "tx-bench and bringup are bench builds");
    assert!(!line("tx").contains("bench"), "the tx build a user installs has no bench commands");
    assert!(!line("tx-bench").contains("bench-extra") && !line("bench").contains("bench-extra"), "TERM-38.1: tx-bench leaves bench-extra out");
    let mut on = Vec::new();
    walk(&root(), &mut |p| {
        if p.file_name().is_some_and(|n| n == "Cargo.toml") {
            let m = std::fs::read_to_string(p).unwrap_or_default();
            // Feature lists and dependency lines (`bench = false` on a [[bin]] is cargo's own benchmark switch).
            for l in m.lines().filter(|l| l.contains("bench") && !l.trim_start().starts_with('#') && l.trim() != "bench = false") {
                // TERM-38.1: `bench-extra` builds on `bench` and is itself only ever asked for by name
                let forwarding = l.starts_with("bench = [") || l.starts_with("tx-bench = [") || l.starts_with("bringup = [") || l.starts_with("bench-extra = [");
                if !forwarding || l.trim_start().starts_with("default") {
                    on.push(format!("{}: {l}", p.display()));
                }
            }
        }
    });
    assert!(on.is_empty(), "only a crate's own bench (or tx-bench, bringup) feature may turn bench on: {on:?}");
    let core = code(&root().join("crates/ferrite-core/src/lib.rs"));
    for m in ["pub mod txtest;", "pub mod txsuite;", "pub mod memmap;"] {
        let before = core.split(m).next().unwrap_or("");
        assert!(core.contains(m) && before.trim_end().ends_with("#[cfg(feature = \"bench\")]"), "{m} only in a bench build");
    }
    let hal = code(&root().join("firmware/src/hal/mod.rs"));
    assert!(hal.contains("#[cfg(all(feature = \"tx\", any(feature = \"bench\", feature = \"flavour-hiram\")))]\npub mod edge;"), "TMR5's bit clock only in a tx bench or Hiram build");
}

/// GOAL-2: the receive-only firmware builds (and the transmit one too). Slow (two firmware builds, a minute or
/// more), so ignored by default: `cargo test -p ferrite-checks -- --ignored`, or CI. Builds into
/// `target/checks` so the image you flash is left alone.
#[test]
#[ignore = "builds the firmware twice; run with -- --ignored"]
fn receive_only_firmware_builds() {
    for features in [&[][..], &["--features", "tx"][..]] {
        let st = std::process::Command::new(env!("CARGO"))
            .current_dir(root())
            .args(["fw", "--target-dir", "target/checks"])
            .args(features)
            .status()
            .expect("cargo");
        assert!(st.success(), "cargo fw {features:?}");
    }
}

/// GOAL-11, DISP-7: English only. Every font is generated from the TTFs in `fonts/` (no stock font data) and
/// holds only Latin code points: printable ASCII, Latin-1 and a few UI symbols, nothing from CJK or other
/// scripts; no pinyin input or translation tables anywhere.
#[test]
fn fonts_are_english_only() {
    let assets = std::fs::read_to_string(root().join("crates/ferrite-ui/src/assets.rs")).unwrap();
    assert!(assets.starts_with("// Generated by tools/mkassets.py"), "fonts come from mkassets.py");
    let mut fonts = 0;
    for block in assets.split("_CODES: [u16;").skip(1) {
        let body = block.split("];").next().unwrap();
        let body = body.split_once('=').map(|(_, b)| b).unwrap_or(body);
        for v in hex_literals(body) {
            assert!(v < 0x2E80, "a font has code point U+{v:04X}, outside Latin and the UI's symbols");
        }
        fonts += 1;
    }
    assert!(fonts >= 5, "found {fonts} font code lists in assets.rs");
    // Each generated font names a TTF that is in fonts/.
    for line in assets.lines().filter(|l| l.starts_with("// ") && l.contains(".ttf,")) {
        let ttf = line.split(": ").nth(1).and_then(|s| s.split(',').next()).unwrap();
        assert!(root().join("fonts").join(ttf).exists(), "{ttf} is not in fonts/");
    }
    let mut hits = Vec::new();
    for dir in ["firmware/src", "crates", "sim/src"] {
        hits.extend(files_using(dir, "pinyin"));
    }
    assert!(hits.is_empty(), "pinyin found in {hits:?}");
}

/// GOAL-11: no voice prompts: no recorded audio ships with the firmware (no WAV, MP3, raw PCM or ADPCM files
/// among the sources and assets).
#[test]
fn no_voice_prompts() {
    let mut audio = Vec::new();
    for dir in ["assets", "firmware", "crates", "fonts"] {
        walk(&root().join(dir), &mut |p| {
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if ["wav", "mp3", "pcm", "adpcm", "ogg", "flac", "raw", "voc"].contains(&ext.as_str()) {
                audio.push(p.display().to_string());
            }
        });
    }
    assert!(audio.is_empty(), "audio files: {audio:?}");
}

/// GOAL-10: no digital voice yet: no codec or digital-voice crate is linked (Codec2 and M17 wait for the
/// baseband checks).
#[test]
fn no_digital_voice_yet() {
    let lock = std::fs::read_to_string(root().join("Cargo.lock")).unwrap();
    for name in lock.lines().filter_map(|l| l.strip_prefix("name = \"")).map(|l| l.trim_end_matches('"')) {
        let n = name.to_lowercase();
        assert!(
            !["codec2", "m17", "mbelib", "ambe", "dmr", "dstar"].iter().any(|d| n.starts_with(d)),
            "digital voice crate linked: {name}"
        );
    }
}

/// TEXT-8: the dictionary is small on purpose, about 570 words, and costs a few KB of flash.
#[test]
fn dictionary_is_small() {
    let words = std::fs::read_to_string(root().join("assets/words/dict.txt")).unwrap();
    let n = words.lines().filter(|l| !l.trim().is_empty()).count();
    assert!((500..=650).contains(&n), "{n} words");
    let bin = std::fs::metadata(root().join("assets/words/dict.bin")).unwrap().len();
    assert!(bin < 4096, "dict.bin is {bin} bytes");
}

/// TONE-12, SND-11: tones that go on air come from the BK4829's generator; only local beeps use DAC1, as stock's
/// key beeps do (decision 100). The DAC tone (`hal::tone`) is used by the board's reset, the bring-up build and
/// the Radio task's `beep`, `dac_notes` (the chime, TONE-8.1's end tone) and `boot_sound` only; the tone code (`ferrite_core::tonegen`) never touches the DAC,
/// and the Radio task never uses the audio DAC's DMA path (`audio::`). BOOT-18.2 (decision 321): the boot sound is a
/// local sound like the key beeps, played once at power-on before anything can key, so it joins them; it is the Radio
/// task's (not the UI's boot path's) because that task owns the speaker amp, which its tick switches every pass.
/// TONE-21: the talk permit (`permit_play`) is a local sound too: DAC1 to the speaker with PC12 low, keyed with the
/// BK4829's microphone off; `tone::start`/`stop` leave DAC channel 2 (the PA drive) as it is (TX-26.1). TX-30.6: the
/// transmit timeout's warning beep (`tx_warn`) likewise, keyed with the microphone off.
#[test]
fn tones_never_use_the_dac() {
    only(
        files_using("firmware/src", "tone::"),
        &[BOARD, "firmware/src/bringup.rs", "firmware/src/hal/clock.rs", "firmware/src/hal/audio.rs", RADIO, "firmware/src/tasks/input_hiram.rs"],
        "the DAC tone",
    );
    let tonegen = code(&root().join("crates/ferrite-core/src/tonegen.rs"));
    assert!(!tonegen.contains("hal::tone") && !tonegen.contains("audio::"), "tonegen must not use the DAC");
    const HIRAM_RADIO: [&str; 4] = ["rad950.rs", "rtcw.rs", "afskbk_hiram.rs", "sat_hiram.rs"];
    let radio: String = rs_files(RADIO)
        .iter()
        .filter(|p| !p.file_name().is_some_and(|n| HIRAM_RADIO.contains(&n.to_string_lossy().as_ref())))
        .map(|p| code(p))
        .collect();
    assert!(!radio.is_empty(), "the Radio task's sources");
    assert!(!radio.contains("audio::"), "the Radio task must not use the audio DAC path");
    let uses: Vec<_> = radio.match_indices("hal::tone::").map(|(i, _)| i).collect();
    let span = |name: &str| {
        let at = radio.find(name).expect(name);
        (at, at + radio[at..].find("\n    }\n").expect("its end"))
    };
    // APRS-6.1's message sound and TONE-8.1's local end tone, through `dac_notes`
    let (beep, chime) = (span("async fn beep"), span("async fn dac_notes"));
    let boot = span("async fn boot_sound"); // BOOT-18.2: the boot sound
    let permit = span("async fn permit_play"); // TONE-21: the talk permit
    let warn = span("async fn tx_warn"); // TX-30.6: the timeout's warning beep
    // TERM-54: the bench builds' `dac` command plays the tone on request (debug.rs, `DebugReq::Dac`'s arm).
    let dac = {
        let at = radio.find("DebugReq::Dac {").expect("the dac command's arm");
        let ans = at + radio[at..].find("DebugAns::Dac").expect("its answer");
        (at, ans + radio[ans..].find('\n').expect("the answer's line"))
    };
    let inside = |i: usize| [beep, chime, boot, permit, warn, dac].iter().any(|s| i > s.0 && i < s.1);
    assert!(uses.iter().all(|&i| inside(i)), "only the beep, the chime and end tone, the boot sound, the talk permit, the timeout's warning and the bench's dac use the DAC tone");
}

/// BCR-14: PA7/PC5, the SI4732's input switch, are set only by the Radio task's path state.
#[test]
fn si_input_pins_belong_to_the_radio_task() {
    only(files_using("firmware/src", "SI_IN"), &[BOARD, RADIO], "PA7/PC5 (SI_IN)");
}

/// GPS-1.1, GPS-22: the GPS task owns the module's power (PA8) and its TX pin PB10 (driven low while keyed); only
/// the board's safe state and the UART driver's pin table name them too.
#[test]
fn gps_pins_belong_to_the_gps_task() {
    only(files_using("firmware/src", "GPS_PWR_N"), &[BOARD, "firmware/src/tasks/gps.rs"], "PA8 (GPS power)");
    only(
        files_using("firmware/src", "pin(GPIOB, 10)"),
        &[BOARD, "firmware/src/tasks/gps.rs", "firmware/src/hal/uart.rs"],
        "PB10 (GPS TX)",
    );
}

/// KEY-2: one table maps the matrix codes, direct keys, PTTs and side keys to logical keys (`ferrite_core::keys`);
/// the firmware's input task scans with it and defines no key map of its own.
#[test]
fn one_key_table() {
    let input = code(&root().join("firmware/src/tasks/input.rs"));
    assert!(input.contains("ferrite_core::keys::"), "the input task uses ferrite_core::keys");
    for def in ["const ROWS: [[u8; 4]; 4]", "const GROUND_ROW: [u8; 4]", "const DIRECT: [u8; 2]"] {
        assert!(files_using("firmware/src", def).is_empty(), "the firmware defines its own `{def}`");
        assert_eq!(files_using("crates", def), ["crates/ferrite-core/src/keys.rs"], "{def}");
    }
}

/// TERM-26: no CHIRP CSV in the terminal: the web app converts CHIRP and RepeaterBook files. The one CSV the
/// terminal reads is a satellite's OMM line (`sat add`, SAT-3), parsed in ferrite-core: lines naming OMM are left out.
#[test]
fn no_csv_in_the_terminal() {
    let mut hits = Vec::new();
    for p in rs_files("crates/ferrite-app/src") {
        let name = p.to_string_lossy();
        let src = code(&p).to_lowercase();
        if name.contains("/term") && src.lines().any(|l| l.contains("csv") && !l.contains("omm") && !l.contains("parse_csv")) {
            hits.push(name.into_owned());
        }
    }
    assert!(hits.is_empty(), "CSV handling in the terminal: {hits:?}");
}

/// HF-17: Ferrite never ships or commits the SSB patch: no binary file in the repository is the size of the
/// patch (15,832 bytes, or with its 64-byte header) but a real PNG picture, and none is named after it.
#[test]
fn ssb_patch_never_committed() {
    let mut found = Vec::new();
    walk(&root(), &mut |p| {
        let n = p.file_name().unwrap().to_string_lossy().to_lowercase();
        let len = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        // Python's bytecode cache (git-ignored) is code, not data: tools/ssbpatch.py's own .pyc is named after it.
        if p.components().any(|c| c.as_os_str() == "__pycache__") {
            return;
        }
        let binary = !matches!(p.extension().and_then(|e| e.to_str()), Some("rs" | "md" | "txt" | "toml" | "py" | "svg" | "html" | "json" | "lock" | "sh" | "yml"));
        // A real PNG (its signature, not just its name) is a picture: a screenshot golden can be the patch's size.
        let png = || std::fs::read(p).is_ok_and(|b| b.starts_with(b"\x89PNG\r\n\x1a\n"));
        if binary && ((15_800..=15_960).contains(&len) && !png() || n.contains("ssb") && !n.ends_with(".png")) {
            found.push(p.display().to_string());
        }
    });
    assert!(found.is_empty(), "possible SSB patch files: {found:?}");
}

/// BOOT-1 (as SAFE-7): the safe state comes first, before RAM is initialised: the reset path's `__pre_init` masks
/// interrupts and calls `before_ram`, whose first act is the board's safe state.
#[test]
fn safe_state_before_ram() {
    let main = std::fs::read_to_string(root().join("firmware/src/main.rs")).unwrap();
    assert!(main.contains("__pre_init:") && main.contains("cpsid i") && main.contains("b before_ram"));
    // Every radio's board that has been written (rm08.rs is a placeholder until plan step 4).
    for f in rs_files(BOARD).into_iter().filter(|f| code(f).contains("pub fn before_ram()")) {
        let board = code(&f);
        let body = board.split("pub fn before_ram()").nth(1).expect("board::before_ram");
        let first = body.lines().map(str::trim).find(|l| !l.is_empty() && *l != "{").unwrap();
        assert_eq!(first, "safe_state();", "{}: before_ram starts with the safe state", f.display());
    }
}

/// PWR-10, GOAL-9: the core sleeps (WFE) whenever every task waits: the thread-mode executor's loop ends each
/// pass with `wfe`.
#[test]
fn core_sleeps_when_idle() {
    let main = code(&root().join("firmware/src/main.rs"));
    assert!(main.contains("cortex_m::asm::wfe()"), "the thread executor's loop sleeps with WFE");
    let fw = std::fs::read_to_string(root().join("firmware/Cargo.toml")).unwrap();
    assert!(fw.contains("executor-thread") && fw.contains("executor-interrupt"));
}

/// CHAN-7, CHAN-9, CHAN-36 (decision 333): no channel list in RAM and no per-channel field at all: the store keeps
/// the member lists of the slots' zones (three, each at most a zone's 256 channels) and reads channel records from
/// flash when asked.
#[test]
fn channels_are_read_on_demand() {
    let store = code(&root().join("crates/ferrite-store/src/store.rs"));
    let body = store.split("pub struct FlashStore").nth(1).unwrap().split("\n}").next().unwrap();
    let per_channel: Vec<_> = body.lines().filter(|l| l.contains("MAX_CHANNELS")).collect();
    assert!(per_channel.is_empty(), "no per-channel field: {per_channel:?}");
    assert!(body.contains("lists: RefCell<[Members; 3]>"), "the slots' member lists");
    let members = code(&root().join("crates/ferrite-store/src/members.rs"));
    assert!(members.contains("nums: [u8; ZONE_CAP as usize / 2 * 3],"), "a list holds a zone's channels at most, 12 bits each");
    assert!(!body.contains("Channel;") && !body.contains("[Channel"), "no channel array in the store");
}

/// DISP-23.1, PWR-23: DMA2's clock bit (CRM AHBEN 0x4002_1014 bit 1) has one owner. Only `hal/audio.rs` names
/// the register; its writes there are each inside a critical section (the DMA1 bit's around the capture, and
/// `dma2_use`, which counts DMA2's users: the playback and the screen light's dither), so neither clears the
/// other's bit and no user drops the clock while another runs. `hal/backlight.rs` may read it (the bench `lcd`
/// readback) but never writes it. TMR8's DMA request enable (IDEN) is the backlight's alone.
#[test]
fn dma2_clock_one_owner() {
    let r = root();
    let named: Vec<String> = rs_files("firmware/src")
        .into_iter()
        .filter(|p| hex_literals(&code(p)).contains(&0x4002_1014))
        .map(|p| p.strip_prefix(&r).unwrap().to_string_lossy().into_owned())
        .collect();
    only(named, &["firmware/src/hal/audio.rs"], "CRM AHBEN's address");
    only(files_using("firmware/src", "CRM_AHBEN"), &["firmware/src/hal/audio.rs", "firmware/src/hal/backlight.rs"], "CRM_AHBEN");
    let bl = code(&r.join("firmware/src/hal/backlight.rs"));
    assert!(!bl.contains("modify(super::audio::CRM_AHBEN") && !bl.contains("wr(super::audio::CRM_AHBEN"), "backlight.rs writes AHBEN");
    let audio = code(&r.join("firmware/src/hal/audio.rs"));
    let writes: Vec<&str> = audio.lines().filter(|l| l.contains("modify(CRM_AHBEN") || l.contains("wr(CRM_AHBEN")).collect();
    assert!(!writes.is_empty());
    let in_cs = |l: &str| l.contains("critical_section::with");
    // dma2_use's two writes sit in its critical section; every other write carries its own.
    let body = audio.split("fn dma2_use").nth(1).expect("dma2_use").split("\n}").next().unwrap();
    assert!(body.contains("critical_section::with"), "dma2_use outside a critical section");
    for l in writes {
        assert!(in_cs(l) || body.contains(l.trim()), "an AHBEN write outside a critical section: {l}");
    }
    only(files_using("firmware/src", "TMR8 + TMR_IDEN"), &["firmware/src/hal/backlight.rs"], "TMR8's DMA request enable");
}

/// The radio feature (`radio-rm08`, `ferrite_core::model`) is tested only where the radios may differ: the model's
/// facts, the screen size, the boards (and the one line in each image that picks its file), the key maps and the
/// screens' face modules. Everything else (App state, key
/// handling, menus, the store, radio control, the link, the decoders, the widgets) is shared and reads `MODEL` or
/// the screen size instead, so a change to it is a change for every radio.
#[test]
fn radio_cfg_stays_in_its_places() {
    // The images' `mod board` lines pick the board's file (firmware, reader and restorer share it).
    // The firmware's `tasks/mod.rs` picks the RM-08's input and link tasks from `board/` the same way.
    const PLACES: [&str; 9] = [
        "crates/ferrite-core/src/model.rs",
        "crates/ferrite-ui/src/panel.rs",
        "crates/ferrite-ui/src/fonts.rs",
        "crates/ferrite-app/src/keys.rs",
        BOARD,
        "firmware/src/main.rs",
        "reader/src/main.rs",
        "restorer/src/main.rs",
        "firmware/src/tasks/mod.rs",
    ];
    for dir in ["crates", "firmware/src", "reader/src", "restorer/src", "sim/src", "sim-web/src", "drivers", "digimodes"] {
        only(files_using(dir, "feature = \"radio-"), &PLACES, "the radio feature");
    }
}

/// The text's sizes are picked in one place: `ferrite_ui::fonts` maps the roles (BODY, BODY_B, MENU, TITLE) to each
/// radio's fonts, by the radio feature (the RM-08's text is never under 16 px, decided Dec 7, 2026; it was the parked
/// `ui-large` feature, an edition of its own, and is now simply how the RM-08 looks). So no file but the fonts
/// module names the RT-950's role fonts (12, 12 bold, 14 and 15 bold px), and no `ui-large` feature comes back:
/// a screen that names a role draws 16 px on the RM-08, and one that named UI_12 would put it back in its image.
/// The PC-only drawing (the simulator's face, the clip check) and the reader's own screen are the exceptions.
#[test]
fn large_cfg_stays_in_its_place() {
    for dir in ["crates", "firmware/src", "reader/src", "restorer/src", "sim/src", "sim-web/src", "drivers", "digimodes"] {
        only(files_using(dir, "feature = \"ui-large\""), &[], "a Large feature (the radio picks the sizes)");
    }
    // (names.rs, font4.rs: their tests name the fonts, the ones kept off the name-font part and the code tables)
    // (tee.rs: the fonts' numbers in the RM-08's screen stream, LINK-80.1; it picks none)
    const NAMED: [&str; 7] = [
        "crates/ferrite-ui/src/tee.rs",
        "crates/ferrite-ui/src/fonts.rs",
        "crates/ferrite-ui/src/assets.rs",
        "crates/ferrite-ui/src/reader.rs",
        "sim/src/face.rs",
        "crates/ferrite-ui/src/names.rs",
        "crates/ferrite-ui/src/font4.rs",
    ];
    for font in ["UI_12", "UI_14", "UI_15B"] {
        for dir in ["crates", "firmware/src", "reader/src", "restorer/src", "sim/src", "sim-web/src"] {
            // the RT-950's drawing (`ui/rt950/`) is the 12 px UI's own: it may name them; so may Ferrite XL's pages it
            // keeps in them for now (ui/UI-LAYERS.md, "Ferrite XL")
            const XL_SMALL: [&str; 6] = [
                "crates/ferrite-app/src/ui/rt950xl/help.rs",
                "crates/ferrite-app/src/ui/rt950xl/sat.rs",
                "crates/ferrite-app/src/ui/rt950xl/hf.rs",
                "crates/ferrite-app/src/ui/rt950xl/xb.rs",
                "crates/ferrite-app/src/ui/rt950xl/acars.rs",
                "crates/ferrite-app/src/ui/rt950xl/scope.rs",
            ];
            const HIRAM_SMALL: [&str; 6] = [
                "crates/ferrite-app/src/screens/hiram.rs",
                "crates/ferrite-app/src/screens/phased.rs",
                "crates/ferrite-app/src/screens/rad950.rs",
                "crates/ferrite-app/src/screens/rfi.rs",
                "crates/ferrite-app/src/screens/rtcw.rs",
                "crates/ferrite-app/src/screens/rtssb.rs",
            ];
            let found = files_using(dir, font)
                .into_iter()
                .filter(|f| {
                    !f.starts_with("crates/ferrite-app/src/ui/rt950/")
                        && !XL_SMALL.contains(&f.as_str())
                        && !HIRAM_SMALL.contains(&f.as_str())
                })
                .collect();
            only(found, &NAMED, font);
        }
    }
}


/// The UI an image is built with (`ui-rt950`, the default; `ui-rm08`; `ui-rt950xl`, Ferrite XL) is named in one
/// place, `ferrite_ui::fonts` (its fonts, bars and per-UI metrics); ferrite-app follows it (build.rs reads ferrite-ui's
/// `links` metadata), and its `cfg(ui = ...)` only lets the RM-08's own home modules lie unused in `screens/mod.rs`. Each screen's drawing is picked by build.rs (`layout!`, FALLBACK), never by a cfg
/// line (crates/ferrite-app/src/screens/UI-LAYERS.md).
#[test]
fn ui_cfg_stays_in_its_places() {
    const PLACES: [&str; 2] = ["crates/ferrite-ui/src/fonts.rs", "crates/ferrite-app/src/screens/mod.rs"];
    for dir in ["crates", "firmware/src", "reader/src", "restorer/src", "sim/src", "sim-web/src", "drivers", "digimodes"] {
        only(files_using(dir, "feature = \"ui-"), &PLACES[..1], "the UI feature");
        only(files_using(dir, "ui = \""), &PLACES[1..], "the UI cfg (ferrite-app's build.rs sets it)");
    }
}

/// A split screen's shared code (`screens/<screen>.rs`, or `screens/<screen>/mod.rs`) works on every screen size: it
/// takes the size from `ferrite_ui::panel` (W, H), never writes 240 or 320, and never asks which layout it is
/// (`LARGE`, `SHORT`, `W > H`). Only a UI's drawing (`ui/<ui>/`) may (ui/UI-LAYERS.md).
#[test]
fn split_screens_share_no_screen_size() {
    let app = root().join("crates/ferrite-app/src");
    let mut found = 0;
    // the split screens (ui/rt950/<screen>.rs) and those split by numbers alone (a module of ui/rt950/geometry.rs)
    let mut names: Vec<String> = std::fs::read_dir(app.join("ui/rt950")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    let geo = std::fs::read_to_string(app.join("ui/rt950/geometry.rs")).unwrap();
    names.extend(geo.lines().filter_map(|l| l.strip_prefix("pub(crate) mod ")).map(|l| format!("{}.rs", l.trim_end_matches(" {"))));
    names.sort();
    names.dedup();
    for name in names {
        let Some(screen) = name.strip_suffix(".rs").filter(|n| !n.ends_with("_tests") && !n.ends_with("_cov") && *n != "geometry") else { continue };
        let p = [app.join(format!("screens/{screen}.rs")), app.join(format!("screens/{screen}/mod.rs"))].into_iter().find(|p| p.exists());
        let p = p.unwrap_or_else(|| panic!("ui/rt950/{name}: no screens/{screen}.rs or screens/{screen}/mod.rs"));
        found += 1;
        let src = code(&p);
        for (i, line) in src.lines().enumerate() {
            let words: Vec<&str> = line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').collect();
            for bad in ["240", "320", "LARGE"] {
                assert!(!words.contains(&bad), "{}:{}: {bad} in shared code: {line}", p.display(), i + 1);
            }
            // the short screen (the RM-08's): `w::SHORT`, `widgets::SHORT` (a screen's own SHORT is its own)
            assert!(!line.contains("w::SHORT") && !line.contains("widgets::SHORT"), "{}:{}: SHORT in shared code: {line}", p.display(), i + 1);
            assert!(!line.contains("W > ") && !line.contains("H > W"), "{}:{}: a layout question in shared code: {line}", p.display(), i + 1);
        }
    }
    assert!(found > 0, "no split screen found");
}

/// `src/ui/` holds one folder per UI and nothing else: rt950, rm08, rt950xl (and the doc). A UI's drawing is
/// reached only through its screen's `layout!` (build.rs) or, for the RM-08's own modules, a `#[path]` line.
#[test]
fn ui_folders_are_the_uis() {
    let ui = root().join("crates/ferrite-app/src/ui");
    for e in std::fs::read_dir(&ui).unwrap() {
        let n = e.unwrap().file_name().into_string().unwrap();
        assert!(["rt950", "rm08", "rt950xl", "UI-LAYERS.md"].contains(&n.as_str()), "src/ui/{n}: not a UI's folder");
    }
}

/// The RM-08 transmits (dry-only lifted Dec 15, 2026, Alex's call): its transmit enable PE6 is named only by its
/// board, raised only through `board::tx_enable` with a TX select by the Radio task's path machine, and the GPIO
/// layer's one way up (`Pin::set`) still checks `DRY_LOW` first (empty on both boards now).
#[test]
fn rm08_transmit_enable_follows_the_tx_select() {
    let board = code(&root().join("firmware/src/board/rm08.rs"));
    assert!(board.contains("pub const TX_EN: Pin = pin(GPIOE, 6);"), "PE6 is the transmit enable");
    let gpio = code(&root().join("firmware/src/hal/gpio.rs"));
    let set = gpio.split("pub fn set(self)").nth(1).expect("Pin::set");
    let set = &set[..set.find("\n    }").unwrap()];
    assert!(set.contains("DRY_LOW") && set.find("DRY_LOW") < set.find("GPIO_SCR"), "Pin::set checks DRY_LOW first: {set}");
    only(files_using("firmware/src", "TX_EN"), &["firmware/src/board/rm08.rs"], "the RM-08's transmit enable");
    only(files_using("firmware/src", "tx_enable("), &["firmware/src/board/rm08.rs", "firmware/src/board/rt950.rs", "firmware/src/tasks/radio/hw.rs"], "the transmit enable");
}

/// SQL-21 (ferrite#132, ferrite#759): the modes that take the chips and return early from the Radio task's tick (HF
/// mode, satellites, ACARS) first mark the slots as not read. ACARS didn't: a slot receiving when it opened stayed
/// receiving for as long as it ran.
#[test]
fn exclusive_modes_unread_the_slots() {
    let src = std::fs::read_to_string(root().join(RADIO).join("tick.rs")).unwrap();
    for m in ["hf", "sat", "acars"] {
        let at = src.find(&format!("\n        if self.{m}.is_some() {{\n")).unwrap_or_else(|| panic!("{m}: its branch in tick()"));
        let first = src[at + 1..].lines().nth(1).unwrap().trim();
        assert!(first.starts_with("self.unread(0)") || first.starts_with("self.unread_slots(0)"), "{m} reads no slot, its branch starts: {first}");
    }
}
