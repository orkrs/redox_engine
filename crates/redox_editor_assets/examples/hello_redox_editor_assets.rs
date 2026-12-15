//! Hello example for `redox_editor_assets` (F14-01).
//!
//! Run: `cargo run -p redox_editor_assets --example hello_redox_editor_assets --release`

#![allow(clippy::unwrap_used)]

fn main() {
    let root = std::env::temp_dir().join(format!("redox_hello_assets_{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("note.txt"), b"hello").unwrap();
    let mut service = redox_editor_assets::AssetService::open(&root).unwrap();
    let changes = service.tick();
    println!(
        "opened {} -> {} change(s) on first tick",
        root.display(),
        changes.len()
    );
    println!(
        "status of note.txt: {:?}",
        service.status("note.txt").map(|_| "tracked")
    );
    drop(service);
    let _ = std::fs::remove_dir_all(&root);
}
