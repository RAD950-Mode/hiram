//! Builds the text pack (decision 335, UPD-22): every `txt!("...")` and `txtc!("...")` literal in `src/`
//! (and the terminal's `no!(t, "...")`, which goes through `txt!`)
//! gets a number, the pack's body (`text_en.bin`, the SPI part's body) holds the texts, and the two macros map each
//! literal to its number, so the text itself never reaches the MCU's flash. (It also compiled the terminal's VT100
//! page templates until Dec 10, 2026.)
//!
//! A text that names the RT-950's keys gives the RM-08's own wording beside it, `txt!("...", rm08 = "...")`: the same
//! number, the RM-08's pack (`text_en_rm08.bin`) holding that wording. Every use of a text gives the same one.
//!
//! Ferrite XL's shorter wording of a text that doesn't fit its 16 px lines goes after it, `txt!("...", xl = "...")`
//! (after an `rm08 = "..."` where there is one): the same number again, in XL's pack (`text_en_xl.bin`).
//!
//! The RM-08's own items (its Bluetooth group, the drive view) keep their texts in `src/z_*` files: read last, so
//! their texts are numbered after everyone else's, and the RT-950's pack leaves them out, as if they weren't there.

use std::fmt::Write as _;

/// A literal and its RM-08 and Ferrite XL wordings, where it has them.
type Alt = (String, Option<Vec<u8>>, Option<Vec<u8>>);

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    texts();
    layouts();
}

// ---- the UI layers (src/ui/UI-LAYERS.md) ----

/// Each UI and the UIs its screens fall back to, in order, where a screen has no layout file of its own: the one place
/// that says so. `rt950` is every screen's base and has no fallback. Ferrite XL is the RT-950 Pro's portrait screen, so
/// it starts from the RT-950's layouts (Alex, Dec 13, 2026), never the RM-08's landscape ones; where its 16 px text
/// doesn't fit them it gets a file of its own. A new UI is a line here, a `pick` in ferrite_ui::fonts and its features.
const FALLBACK: &[(&str, &[&str])] = &[("rt950", &[]), ("rm08", &["rt950"]), ("rt950xl", &["rt950"])];

/// For every split screen (`src/ui/rt950/<screen>.rs`), `$OUT_DIR/layouts/<screen>.rs`: the `mod layout;` line that
/// builds the chosen UI's file (`src/ui/<ui>/<screen>.rs`), or its fallback's ([`FALLBACK`]). A screen's `mod.rs` reads it
/// with `layout!("<screen>")`.
fn layouts() {
    // the UI is ferrite-ui's (its `ui-*` feature; its build.rs says which): ferrite-app has no switch of its own
    let ui_owned = std::env::var("DEP_FERRITE_UI_UI").expect("ferrite-ui's build script names the UI");
    let ui: &str = FALLBACK.iter().map(|f| f.0).find(|u| *u == ui_owned).unwrap_or_else(|| panic!("UI {ui_owned} has no FALLBACK line"));
    // `cfg(ui = "...")` for the few lines that must know (screens/mod.rs; the rule test keeps it there)
    let all: Vec<String> = FALLBACK.iter().map(|f| format!("{:?}", f.0)).collect();
    println!("cargo::rustc-check-cfg=cfg(ui, values({}))", all.join(", "));
    println!("cargo::rustc-cfg=ui={ui:?}");
    let chain: Vec<&str> = core::iter::once(ui).chain(FALLBACK.iter().find(|f| f.0 == ui).unwrap().1.iter().copied()).collect();
    let src = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("src/ui");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("layouts");
    std::fs::create_dir_all(&out).unwrap();
    println!("cargo:rerun-if-changed={}", src.display());
    for f in FALLBACK {
        println!("cargo:rerun-if-changed={}", src.join(f.0).display());
    }
    // the split screens: every `src/ui/rt950/<screen>.rs` (the RT-950's drawing is every screen's last fallback)
    let mut screens: Vec<String> = std::fs::read_dir(src.join("rt950"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter_map(|n| n.strip_suffix(".rs").map(str::to_owned))
        .filter(|n| !n.ends_with("_tests") && !n.ends_with("_cov") && n != "geometry")
        .collect();
    screens.sort();
    // each UI's numbers for screens whose drawing differs only in them (`ui/<ui>/geometry.rs`, a module per screen):
    // the UI's own file or its fallback's, as `screens::geometry`
    {
        let file = chain.iter().map(|u| src.join(u).join("geometry.rs")).find(|f| f.exists()).unwrap();
        let text = format!("// the {ui} UI's numbers, written by build.rs (FALLBACK)\n#[path = {:?}]\npub(crate) mod geometry;\n", file.display().to_string());
        let path = out.join("geometry.rs");
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&path, text).unwrap();
        }
    }
    // the UI's own tests, never a fallback's (a UI's tests check its own geometry): `ui/<ui>/<screen>_tests.rs` as a
    // child of crate::tests (its harness, `T`) and `ui/<ui>/<screen>_cov.rs` of screens::cov (the cov harness), each
    // module named after its screen, so a shared test asks `ui::home::...` of whichever UI this is
    for (kind, harness) in [("tests", "crate::tests"), ("cov", "screens::cov")] {
        let mut text = String::new();
        for name in &screens {
            let t = src.join(ui).join(format!("{name}_{kind}.rs"));
            if t.exists() {
                let _ = writeln!(text, "/// {name}'s tests of the {ui} UI's drawing ({harness})\n#[path = {:?}]\npub(crate) mod {name};", t.display().to_string());
            }
        }
        let path = out.join(format!("{kind}.rs"));
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&path, text).unwrap();
        }
    }
    for name in &screens {
        let file = chain.iter().map(|u| src.join(u).join(format!("{name}.rs"))).find(|f| f.exists()).unwrap();
        let from = file.parent().unwrap().file_name().unwrap().to_str().unwrap();
        let text = format!(
            "// {name}: the {ui} UI's layout (ui/{from}/{name}.rs), written by build.rs (FALLBACK). Private: a glob import of the\n// screen (`use super::lists::*`) must not bring it in; the UI's own tests reach it as `drawing`.\n#[path = {:?}]\npub(crate) mod layout_{name};\nuse layout_{name} as layout;\n/// This build's UI, as ferrite_ui::fonts picked it: the two agree.\nconst _: () = assert!(crate::screens::same(ferrite_ui::fonts::UI, {ui:?}));\n",
            file.display().to_string()
        );
        let path = out.join(format!("{name}.rs"));
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&path, text).unwrap();
        }
    }
}

// ---- the text pack ----

/// Where a source file's texts are numbered, as a path compared by components (as `rs_files` walks): its own path,
/// except under `src/ui/<ui>/`, where a screen's drawing (`<screen>.rs`, `<screen>/...`, its tests) is read right
/// after `src/screens/<screen>`'s shared code and an RM-08-only file (`z_*`) with the other `z_` files, last.
fn text_key(f: &std::path::Path) -> std::path::PathBuf {
    let s = f.to_string_lossy().replace('\\', "/");
    let Some((ui, file)) = s.strip_prefix("src/ui/").and_then(|r| r.split_once('/')) else { return f.to_path_buf() };
    if file.starts_with("z_") {
        return std::path::PathBuf::from(format!("src/{file}"));
    }
    let screen = file.split(['/', '.']).next().unwrap().trim_end_matches("_tests").trim_end_matches("_cov");
    // after the shared directory's files (`screens/home/~ui/...`), or right after the shared file (`screens/xb.rs~ui`)
    if std::path::Path::new(&format!("src/screens/{screen}")).is_dir() {
        std::path::PathBuf::from(format!("src/screens/{screen}/~ui/{ui}/{file}"))
    } else {
        std::path::PathBuf::from(format!("src/screens/{screen}.rs~ui/{ui}/{file}"))
    }
}

/// A `txt!`/`txtc!` literal: its source text between the quotes (what the macro arm matches) and its value.
struct Lit {
    raw: String,
    value: Vec<u8>,
}

/// The string literal starting at `b[i]` (a `"`): its raw text and value, and where it ends.
fn literal(b: &[u8], i: usize) -> Result<(Lit, usize), String> {
    let mut j = i + 1;
    let mut v = Vec::new();
    while j < b.len() && b[j] != b'"' {
        if b[j] == b'\\' {
            j += 1;
            match b[j] {
                b'n' => v.push(b'\n'),
                b't' => v.push(b'\t'),
                b'r' => v.push(b'\r'),
                b'0' => v.push(0),
                b'\\' | b'"' | b'\'' => v.push(b[j]),
                b'x' => {
                    v.push(u8::from_str_radix(std::str::from_utf8(&b[j + 1..j + 3]).unwrap(), 16).map_err(|e| e.to_string())?);
                    j += 2;
                }
                b'u' => {
                    let end = j + b[j..].iter().position(|&c| c == b'}').ok_or("no } in \\u{}")?;
                    let h = std::str::from_utf8(&b[j + 2..end]).unwrap();
                    let c = char::from_u32(u32::from_str_radix(h, 16).map_err(|e| e.to_string())?).ok_or("bad \\u")?;
                    let mut t = [0u8; 4];
                    v.extend_from_slice(c.encode_utf8(&mut t).as_bytes());
                    j = end;
                }
                b'\n' => {
                    while j + 1 < b.len() && b[j + 1].is_ascii_whitespace() {
                        j += 1;
                    }
                }
                c => return Err(format!("unknown escape \\{}", c as char)),
            }
            j += 1;
        } else {
            v.push(b[j]);
            j += 1;
        }
    }
    if j >= b.len() {
        return Err("no closing quote".into());
    }
    Ok((Lit { raw: String::from_utf8(b[i + 1..j].to_vec()).unwrap(), value: v }, j + 1))
}

fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    v.sort();
    for p in v {
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// The text pack: every literal of `txt!(` and `txtc!(` in `src/`, in file order, each once.
fn texts() {
    println!("cargo:rerun-if-changed=src");
    let mut files = Vec::new();
    rs_files(std::path::Path::new("src"), &mut files);
    // read in the order of each file's place (`text_key`): a UI's drawing beside its screen's shared code, the RM-08's
    // own (`ui/rm08/z_*`) last, so moving drawing into `ui/` numbers no text anew
    files.sort_by_key(|f| text_key(f));
    let mut lits: Vec<Lit> = Vec::new();
    // each `txt!`/`txtc!` text's RM-08 wording and Ferrite XL's, when it has its own
    let mut alts: Vec<Alt> = Vec::new();
    // the shared texts: those before the first `z_` file's (the RT-950's pack)
    let mut shared: Option<usize> = None;
    for f in &files {
        let rm08_only = f.components().any(|c| c.as_os_str().to_str().is_some_and(|n| n.starts_with("z_")));
        if rm08_only && shared.is_none() {
            shared = Some(lits.len());
        }
        assert!(rm08_only || shared.is_none(), "{}: read after a z_ file (only z_ files may sort last)", f.display());
        let src = std::fs::read_to_string(f).unwrap();
        let b = src.as_bytes();
        let mut i = 0;
        // The terminal's refusals, `no!(t, "...", ...)` (term/cmd.rs), go through `txt!` too.
        let mut k = 0;
        while let Some(p) = src[k..].find("no!(") {
            let at = k + p;
            k = at + 4;
            let line_start = src[..at].rfind('\n').map_or(0, |n| n + 1);
            if src[line_start..at].contains("//") || at > 0 && (b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_') {
                continue;
            }
            // the first argument (an expression without quotes), a comma, then the literal
            let Some(q) = src[k..].find(['"', ')', ';']) else { continue };
            if b[k + q] != b'"' || !src[k..k + q].contains(',') {
                continue;
            }
            let (lit, _) = literal(b, k + q).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            if lit.value.len() > 255 {
                panic!("{}: a text of {} bytes (255 at most: split it): {}", f.display(), lit.value.len(), lit.raw);
            }
            if !lits.iter().any(|l| l.raw == lit.raw) {
                lits.push(lit);
            }
        }
        while let Some(p) = src[i..].find("txt") {
            let at = i + p;
            i = at + 3;
            let rest = &src[at..];
            let skip = if rest.starts_with("txt!(") {
                5
            } else if rest.starts_with("txtc!(") {
                6
            } else {
                continue;
            };
            // not in a comment, nor part of a longer name
            let line_start = src[..at].rfind('\n').map_or(0, |n| n + 1);
            if src[line_start..at].contains("//") || at > 0 && (b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_') {
                continue;
            }
            let mut j = at + skip;
            while b[j].is_ascii_whitespace() {
                j += 1;
            }
            if b[j] != b'"' {
                continue; // the macro's own definition (`$t`)
            }
            let (lit, end) = literal(b, j).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            if lit.value.len() > 255 {
                panic!("{}: a text of {} bytes (255 at most: split it): {}", f.display(), lit.value.len(), lit.raw);
            }
            // the RM-08's own wording and Ferrite XL's, if any: `txt!("...", rm08 = "...", xl = "...")`
            let (rm08, xl, end) = alternate(b, end).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            for a in [&rm08, &xl].into_iter().flatten() {
                if a.value.len() > 255 {
                    panic!("{}: a text of {} bytes (255 at most: split it): {}", f.display(), a.value.len(), a.raw);
                }
            }
            let (rm08, xl) = (rm08.map(|a| a.value), xl.map(|a| a.value));
            match alts.iter().position(|(raw, _, _)| *raw == lit.raw) {
                Some(k) if alts[k].1 != rm08 || alts[k].2 != xl => {
                    panic!("{}: \"{}\" has another RM-08 or XL wording elsewhere: give every use the same one", f.display(), lit.raw)
                }
                Some(_) => {}
                None => alts.push((lit.raw.clone(), rm08, xl)),
            }
            if !lits.iter().any(|l| l.raw == lit.raw) {
                lits.push(lit);
            }
            i = end;
        }
    }
    assert!(lits.len() < 31 << 6, "too many texts for txtc!'s two characters");
    let rt950: Vec<&[u8]> = lits[..shared.unwrap_or(lits.len())].iter().map(|l| l.value.as_slice()).collect();
    let rm08: Vec<&[u8]> = lits
        .iter()
        .map(|l| alts.iter().find(|(raw, _, _)| *raw == l.raw).and_then(|(_, a, _)| a.as_deref()).unwrap_or(&l.value))
        .collect();
    // Ferrite XL's pack: the RT-950's texts (its keys are the RT-950's) in XL's shorter wording where a text has one,
    // for the 16 px text on the RT-950's width
    let xl: Vec<&[u8]> = lits[..shared.unwrap_or(lits.len())]
        .iter()
        .map(|l| alts.iter().find(|(raw, _, _)| *raw == l.raw).and_then(|(_, _, a)| a.as_deref()).unwrap_or(&l.value))
        .collect();
    let mut rs = String::from("// Generated by build.rs from the txt!/txtc! literals in src/ (the text pack).\n");
    rs.push_str("/// A text in the text pack, by its literal: its number (UPD-22).\n#[allow(unused_macros)]\nmacro_rules! txt {\n");
    for (k, l) in lits.iter().enumerate() {
        writeln!(rs, "    (\"{}\" $(, rm08 = $a:literal)? $(, xl = $x:literal)? $(,)?) => {{ $crate::text::Txt({k}) }};", l.raw).unwrap();
    }
    rs.push_str("    ($t:tt) => { compile_error!(\"txt!: a string literal\") };\n");
    rs.push_str("}\n/// A text's number as two characters, for a table string (`concat!`): `text::code`.\n#[allow(unused_macros)]\nmacro_rules! txtc {\n");
    for (k, l) in lits.iter().enumerate() {
        // a control character, then one of 0x20-0x5F: never a `|`, so a table string's fields still split
        writeln!(rs, "    (\"{}\" $(, rm08 = $a:literal)? $(, xl = $x:literal)? $(,)?) => {{ \"\\u{{{:x}}}\\u{{{:x}}}\" }};", l.raw, 1 + (k >> 6), 0x20 + (k & 0x3F)).unwrap();
    }
    rs.push_str("    ($t:tt) => { compile_error!(\"txtc!: a string literal\") };\n}\n");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out.join("txt_macros.rs"), rs).unwrap();
    std::fs::write(out.join("text_en.bin"), pack(&rt950)).unwrap();
    std::fs::write(out.join("text_en_rm08.bin"), pack(&rm08)).unwrap();
    std::fs::write(out.join("text_en_xl.bin"), pack(&xl)).unwrap();
}

/// A text pack's body: count u16, 0 u16, an entry per text (offset from the body's start, length in the top 8
/// bits), the texts.
fn pack(texts: &[&[u8]]) -> Vec<u8> {
    let n = texts.len();
    let mut body = Vec::new();
    body.extend_from_slice(&(n as u16).to_le_bytes());
    body.extend_from_slice(&[0, 0]);
    let mut at = 4 + 4 * n;
    for t in texts {
        body.extend_from_slice(&((at as u32) | (t.len() as u32) << 24).to_le_bytes());
        at += t.len();
    }
    for t in texts {
        body.extend_from_slice(t);
    }
    body
}

/// After a `txt!`/`txtc!` literal ending at `b[i]`: the RM-08's own wording, `, rm08 = "..."`, and Ferrite XL's,
/// `, xl = "..."` (in that order), each if there, and where the call's arguments end.
fn alternate(b: &[u8], i: usize) -> Result<(Option<Lit>, Option<Lit>, usize), String> {
    let mut end = i;
    let (mut rm08, mut xl) = (None, None);
    loop {
        let mut j = end;
        while b[j].is_ascii_whitespace() {
            j += 1;
        }
        if b[j] != b',' {
            return Ok((rm08, xl, end));
        }
        j += 1;
        while b[j].is_ascii_whitespace() {
            j += 1;
        }
        let which = if b[j..].starts_with(b"rm08") && rm08.is_none() && xl.is_none() {
            4
        } else if b[j..].starts_with(b"xl") && xl.is_none() {
            2
        } else if b[j] == b')' {
            return Ok((rm08, xl, end)); // a trailing comma
        } else {
            return Err("txt!: after the text, only `rm08 = \"...\"` and then `xl = \"...\"`".into());
        };
        j += which;
        while b[j].is_ascii_whitespace() || b[j] == b'=' {
            j += 1;
        }
        if b[j] != b'"' {
            return Err("txt!: rm08 = or xl = a string literal".into());
        }
        let (lit, e) = literal(b, j)?;
        if which == 4 {
            rm08 = Some(lit);
        } else {
            xl = Some(lit);
        }
        end = e;
    }
}
