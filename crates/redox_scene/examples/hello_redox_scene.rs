//! Hello example for `redox_scene` (F14-01).
//!
//! Run: `cargo run -p redox_scene --example hello_redox_scene --release`

#![allow(clippy::unwrap_used)]

use redox_scene::save::SaveManager;

fn main() {
    let dir = std::env::temp_dir().join(format!("redox_hello_scene_{}", std::process::id()));
    let mgr = SaveManager::new(&dir, 1, 1);
    mgr.save("hello", "RedOx hello save", "greeting=hello\nanswer=42\n")
        .unwrap();
    let loaded = mgr.load("hello").unwrap();
    println!("payload = {:?}", loaded.payload);
    let _ = std::fs::remove_dir_all(&dir);
}
