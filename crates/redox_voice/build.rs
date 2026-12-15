//! Links the system libopus (`-lopus`). Windows needs an import library next to
//! opus.dll and is not wired yet; Linux/macOS link the system library directly.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if cfg!(target_family = "unix") {
        println!("cargo:rustc-link-lib=opus");
    }
}
