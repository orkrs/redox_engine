//! Hello example for `redox_input` (F14-01).
//!
//! Run: `cargo run -p redox_input --example hello_redox_input --release`

#![allow(clippy::unwrap_used)]

use redox_input::InputState;

fn main() {
    let mut input = InputState::new();
    // A focused text field opts into typed text + IME composition.
    input.text.set_wants_text(true);
    input.text.type_text("hello");
    input.text.set_preedit("に", None);
    println!("typed = {:?}", input.text.typed());
    println!(
        "preedit = {:?}",
        input.text.preedit().map(|p| p.text.as_str())
    );
    println!(
        "gameplay action 'jump' active = {}",
        input.action_active("jump")
    );
}
