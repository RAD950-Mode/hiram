//! DISP-9: views never use literal RGB. A raw `rgb565(..)` in the UI's drawing code passes every theme unmapped
//! (`theme::map` changes only the token colours), so it can be right in dark and unreadable in daylight (ferrite#761:
//! the satellite list's row of a pass that is up). This test reads the UI's source (ferrite-app's and ferrite-ui's,
//! outside the palette itself, `gfx.rs` and `theme.rs`, and outside tests) and fails on a raw colour that isn't in
//! [`ALLOWED`] with a reason. The runtime check of what that costs is `tests::contrast`.

use std::path::{Path, PathBuf};
use std::string::String;
use std::vec::Vec;

/// The raw colours drawn on purpose: (the file, relative to `crates/`, a piece of the line, why). A file's line
/// with `rgb565(` must contain the piece of an entry for its file; every entry must still match a line.
const ALLOWED: &[(&str, &str, &str)] = &[
    // the scope's spectrum and waterfall: a gradient no theme swaps; night red and the Colour theme keep its levels at
    // each colour's own brightness (DISP-18, SCOPE-6)
    ("ferrite-app/src/screens/scope.rs", "0 | 1 => rgb565(", "the waterfall's gradient (SCOPE-6, DISP-18)"),
    ("ferrite-app/src/screens/scope.rs", "2 => rgb565(", "the waterfall's gradient"),
    ("ferrite-app/src/screens/scope.rs", "3 | 4 => rgb565(", "the waterfall's gradient"),
    ("ferrite-app/src/screens/scope.rs", "5 | 6 => rgb565(", "the waterfall's gradient"),
    ("ferrite-app/src/ui/rt950/scope.rs", "rgb565(0x4D, 0x80, 0xC0)", "the spectrum's bars, part of the scope's gradient"),
    ("ferrite-app/src/ui/rt950xl/scope.rs", "rgb565(0x4D, 0x80, 0xC0)", "the spectrum's bars, part of the scope's gradient"),
    ("ferrite-app/src/ui/rm08/scope.rs", "rgb565(0x4D, 0x80, 0xC0)", "the spectrum's bars, part of the scope's gradient"),
    // pictures, not UI colours
    ("ferrite-app/src/screens/sstv.rs", "usstv::color::rgb565(", "an SSTV image's pixels"),
    // already a theme's own colour: drawn only in daylight
    ("ferrite-app/src/ui/rm08/home/land.rs", "const DAY_SEL: u16 = rgb565(", "daylight's selected row, drawn only in daylight"),
    // waiting on a design call (the PR that added this check lists them, Dec 22, 2026): each reads in every theme
    // (the contrast audit passes) but doesn't follow it
    ("ferrite-app/src/screens/lowpower.rs", "const LP_", "Low Power Mode's own look (PWR-24.7): its palette per theme is a design call"),
    ("ferrite-app/src/screens/hf.rs", "let (cw_c, data_c, ph_c, bc_c) = (rgb565(", "the band plan strip's segment tints (no text on them): daylight's set is a design call"),
    ("ferrite-app/src/ui/rt950/sat.rs", "rgb565(0x1B, 0x1F, 0x25)", "the pass list's row rules: dark hairlines in daylight (LINE is brighter in dark): design call"),
    ("ferrite-app/src/ui/rt950xl/sat.rs", "rgb565(0x1B, 0x1F, 0x25)", "the pass list's row rules: design call"),
    ("ferrite-app/src/ui/rm08/sat.rs", "rgb565(0x1B, 0x1F, 0x25)", "the pass list's row rules: design call"),
    ("ferrite-app/src/ui/rt950/sat.rs", "rgb565(0x1F, 0x24, 0x2B)", "the sky plot's rings and cross: dark in daylight: design call"),
    ("ferrite-app/src/ui/rt950xl/sat.rs", "rgb565(0x1F, 0x24, 0x2B)", "the sky plot's rings and cross: design call"),
    ("ferrite-app/src/ui/rm08/sat.rs", "rgb565(0x1F, 0x24, 0x2B)", "the sky plot's rings and cross: design call"),
];

/// The UI's drawing code: `.rs` files under ferrite-app's and ferrite-ui's `src`, without the palette (`gfx.rs`,
/// `theme.rs`), the host-only checks (`contrast.rs`, `clipcheck.rs`) and tests (`tests/`, `cov/`, `tests.rs`,
/// `*_cov.rs`, `*_tests.rs`).
fn sources() -> Vec<(String, PathBuf)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = Vec::new();
    for root in ["ferrite-app/src", "ferrite-ui/src"] {
        let mut stack = std::vec![crates.join(root)];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                if p.is_dir() {
                    if !matches!(name.as_str(), "tests" | "cov") {
                        stack.push(p);
                    }
                } else if name.ends_with(".rs")
                    && !matches!(name.as_str(), "gfx.rs" | "theme.rs" | "contrast.rs" | "clipcheck.rs" | "tests.rs")
                    && !name.ends_with("_cov.rs")
                    && !name.ends_with("_tests.rs")
                {
                    let rel = p.strip_prefix(&crates).unwrap().to_string_lossy().replace('\\', "/");
                    out.push((rel, p));
                }
            }
        }
    }
    out.sort();
    out
}

/// DISP-9: no raw colour in the UI's drawing code but the ones [`ALLOWED`] says why.
#[test]
fn no_raw_colours_in_the_ui() {
    let mut used = std::vec![false; ALLOWED.len()];
    let mut bad = Vec::new();
    let files = sources();
    assert!(files.len() > 100, "the UI's sources found: {}", files.len());
    for (rel, path) in files {
        let src = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = src.lines().collect();
        for (n, line) in lines.iter().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if line.trim_start().starts_with("#[cfg(test)]") && lines.get(n + 1).is_some_and(|l| l.trim_start().starts_with("mod ")) {
                break; // the file's tests (they come last)
            }
            if !code.contains("rgb565(") {
                continue;
            }
            match ALLOWED.iter().position(|&(f, piece, _)| f == rel && code.contains(piece)) {
                Some(i) => used[i] = true,
                None => bad.push(std::format!("  {rel}:{}: {}", n + 1, line.trim())),
            }
        }
    }
    assert!(
        bad.is_empty(),
        "raw colours in the UI (DISP-9): use a token (gfx.rs, theme.rs) so every theme maps it, or add it to ALLOWED with a reason:\n{}",
        bad.join("\n")
    );
    let stale: Vec<String> = ALLOWED.iter().zip(&used).filter(|(_, &u)| !u).map(|((f, piece, _), _)| std::format!("  {f}: {piece}")).collect();
    assert!(stale.is_empty(), "ALLOWED entries that match nothing now (remove them):\n{}", stale.join("\n"));
}
