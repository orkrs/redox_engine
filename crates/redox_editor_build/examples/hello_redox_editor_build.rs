//! Hello example for `redox_editor_build` (F14-01).
//!
//! Run: `cargo run -p redox_editor_build --example hello_redox_editor_build --release`

#![allow(clippy::unwrap_used)]

fn main() {
    // An empty directory is not a project: validation reports it honestly.
    let root = std::env::temp_dir().join(format!("redox_hello_build_{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    match redox_editor_build::validate_project(&root) {
        Ok(report) => println!(
            "issues = {} has_errors = {}",
            report.issues.len(),
            report.has_errors()
        ),
        Err(e) => println!("not a project yet (expected for an empty dir): {e}"),
    }
    let _ = std::fs::remove_dir_all(&root);
}
