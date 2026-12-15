//! Hello example for `redox_editor_core` (F14-01).
//!
//! Run: `cargo run -p redox_editor_core --example hello_redox_editor_core --release`

#![allow(clippy::unwrap_used)]

use redox_editor_core::log::EditorLog;

fn main() {
    let log = EditorLog::new();
    log.info("hello from the editor log");
    log.warn("a warning worth seeing");
    log.error("and an error");
    let lines = log.lines();
    println!("{} lines retained:", lines.len());
    for line in &lines {
        println!("  {line}");
    }
}
