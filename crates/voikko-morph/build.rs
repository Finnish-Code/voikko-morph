//! Linker search path for libvoikko: `VOIKKO_LIB_DIR`, otherwise Homebrew's default locations
//! (macOS). Elsewhere the system linker finds the library on its own.
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=VOIKKO_LIB_DIR");
    if let Ok(dir) = std::env::var("VOIKKO_LIB_DIR") {
        println!("cargo:rustc-link-search=native={dir}");
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        for dir in ["/opt/homebrew/lib", "/usr/local/lib"] {
            if Path::new(dir).join("libvoikko.dylib").exists() {
                println!("cargo:rustc-link-search=native={dir}");
                return;
            }
        }
    }
}
