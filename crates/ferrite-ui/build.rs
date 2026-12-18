//! Tells the crates that draw with ferrite-ui which UI this build is (`ui-*` features; ui/UI-LAYERS.md in
//! ferrite-app): `cargo:ui=<name>`, which their build scripts read as `DEP_FERRITE_UI_UI`. The feature here is the
//! only switch: ferrite-app's screens follow it, whoever turned it on.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let on = |f: &str| std::env::var_os(format!("CARGO_FEATURE_UI_{}", f.to_uppercase())).is_some();
    let ui = if on("rm08") || on("radio_rm08") { "rm08" } else if on("rt950xl") { "rt950xl" } else { "rt950" };
    println!("cargo:ui={ui}");
}
