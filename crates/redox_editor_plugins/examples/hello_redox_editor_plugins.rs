//! Hello example for `redox_editor_plugins` (F14-01).
//!
//! Run: `cargo run -p redox_editor_plugins --example hello_redox_editor_plugins --release`

#![allow(clippy::unwrap_used)]

use redox_editor_plugins::PluginRegistry;

fn main() {
    let mut registry = PluginRegistry::new();
    registry.register_panel("hello", "Hello Panel");
    println!("panels = {}", registry.panels().len());
    println!(
        "commands = {} importers = {}",
        registry.commands().len(),
        registry.importers().len()
    );
    for panel in registry.panels() {
        println!("  panel {} ({})", panel.id, panel.title);
    }
}
