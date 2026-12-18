use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("memory.x", out.join("memory.x")).unwrap();
    // No PROVIDEs: src/main.rs supplies all 96 peripheral vectors itself (as the firmware's device.x).
    fs::write(out.join("device.x"), "/* src/main.rs supplies the peripheral vectors */\n").unwrap();
    println!("cargo:rerun-if-changed=memory.x");
    // The radio's MEMORY block (ferrite_core::model), which memory.x INCLUDEs as radio.x.
    let radio = if env::var_os("CARGO_FEATURE_RADIO_RM08").is_some() { "rm08" } else { "rt950" };
    fs::copy(format!("memory/{radio}.x"), out.join("radio.x")).unwrap();
    println!("cargo:rerun-if-changed=memory/{radio}.x");
    println!("cargo:rustc-link-search={}", out.display());
}
