//! Builds the vendored ufbx loader plus the project shim when the `fbx` feature is on;
//! a no-op otherwise (the feature is opt-in so default builds never compile C).
fn main() {
    println!("cargo:rerun-if-changed=vendor/ufbx/ufbx.c");
    println!("cargo:rerun-if-changed=vendor/ufbx/ufbx.h");
    println!("cargo:rerun-if-changed=vendor/ufbx/shim.c");
    println!("cargo:rerun-if-changed=vendor/ufbx/shim.h");
    if !cfg!(feature = "fbx") {
        return;
    }
    cc::Build::new()
        .file("vendor/ufbx/ufbx.c")
        .file("vendor/ufbx/shim.c")
        .define("UFBX_REAL_IS_FLOAT", "1")
        .compile("redox_ufbx");
}
