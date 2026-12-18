use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("memory.x", out.join("memory.x")).unwrap();
    // No PROVIDEs: src/main.rs supplies all 96 peripheral vectors itself (as the reader does).
    fs::write(out.join("device.x"), "/* src/main.rs supplies the peripheral vectors */\n").unwrap();
    println!("cargo:rerun-if-changed=memory.x");
    // The RM-08's MEMORY block (app at 0x08004000), the reader's own file: one place for the map.
    fs::copy("../reader/memory/rm08.x", out.join("radio.x")).unwrap();
    println!("cargo:rerun-if-changed=../reader/memory/rm08.x");
    println!("cargo:rustc-link-search={}", out.display());
}
