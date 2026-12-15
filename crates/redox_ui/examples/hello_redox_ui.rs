//! Hello example for `redox_ui` (F14-01).
//!
//! Run: `cargo run -p redox_ui --example hello_redox_ui --release`

#![allow(clippy::unwrap_used)]

use redox_ui::game::{Node, Rect, TextEditState, UiScale, approx_text, layout};

fn main() {
    let name = TextEditState::new("fox");
    let tree = Node::column(8.0)
        .padding(12.0)
        .child(Node::label("Player"))
        .child(Node::text_input("name", &name))
        .child(Node::button("play", "Play"));
    let scale = UiScale::new(1280.0, 720.0);
    let ui = layout(&tree, scale.root(0.03), &approx_text);
    println!("items = {}", ui.items.len());
    println!(
        "focusables = {:?}",
        ui.focusables()
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>()
    );
    println!(
        "text inputs = {:?}",
        ui.text_inputs()
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>()
    );
    let _ = Rect::default();
}
