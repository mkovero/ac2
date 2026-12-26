//! The daemon's test helpers, which `ac2d-rig` shares, name cargo's test scratch folder: only
//! test targets are given one.
fn main() {
    let out = std::env::var("OUT_DIR").unwrap_or_default();
    println!("cargo:rustc-env=CARGO_TARGET_TMPDIR={out}");
    println!("cargo:rerun-if-changed=build.rs");
}
