//! Copies `vendor/openvr_api.dll` (OpenVR SDK v2.15.6) next to the built executable.

use std::path::PathBuf;

fn main() {
    let src =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("vendor/openvr_api.dll");
    println!("cargo:rerun-if-changed={}", src.display());
    // OUT_DIR is target/<profile>/build/<pkg>-<hash>/out; the exe lives in target/<profile>.
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let build_dir = out
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .expect("OUT_DIR has no build/");
    let profile_dir = build_dir.parent().unwrap();
    std::fs::copy(&src, profile_dir.join("openvr_api.dll")).expect("copy openvr_api.dll");
}
