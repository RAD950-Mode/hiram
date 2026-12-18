use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for f in ["memory.x", "device.x"] {
        fs::copy(f, out.join(f)).unwrap();
        println!("cargo:rerun-if-changed={f}");
    }
    radio_memory(&out);
    println!("cargo:rustc-link-search={}", out.display());
}

/// The radio's MEMORY block (ferrite_core::model), which memory.x INCLUDEs as radio.x.
fn radio_memory(out: &std::path::Path) {
    let radio = if env::var_os("CARGO_FEATURE_RADIO_RM08").is_some() { "rm08" } else { "rt950" };
    let f = format!("memory/{radio}.x");
    fs::copy(&f, out.join("radio.x")).unwrap();
    println!("cargo:rerun-if-changed={f}");
}
