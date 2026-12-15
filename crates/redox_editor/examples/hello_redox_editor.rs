//! Hello example for `redox_editor` (F14-01).
//!
//! Run: `cargo run -p redox_editor --example hello_redox_editor --release`

#![allow(clippy::unwrap_used)]

fn main() {
    // The editor binary's hello: version + an in-process plugin host smoke.
    // (The GUI itself starts with `cargo run -p redox_editor`.)
    println!("RedOx Studio {}", env!("CARGO_PKG_VERSION"));
    let mut registry = redox_editor_plugins::PluginRegistry::new();
    registry.register_panel("hello", "Hello Panel");
    println!(
        "plugin host ready: {} panel(s) registered",
        registry.panels().len()
    );
}
