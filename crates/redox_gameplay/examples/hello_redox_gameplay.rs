//! Hello example for `redox_gameplay` (F14-01).
//!
//! Run: `cargo run -p redox_gameplay --example hello_redox_gameplay --release`

#![allow(clippy::unwrap_used)]

use redox_gameplay::{Ability, AttributeSet, StateTreeComponent, try_activate_ability};

fn main() {
    // GAS-lite minimum (frozen by ADR 0019): pay stamina, start cooldown.
    let mut attrs = AttributeSet::default_character();
    let mut dash = Ability::new(1, 2.0, 20.0);
    println!(
        "dash ready = {}",
        try_activate_ability(&mut attrs, &mut dash)
    );
    println!("stamina after = {:.0}", attrs.stamina.current);

    // StateTree (live surface): patrol -> chase on proximity.
    let mut agent = StateTreeComponent::patrol_chase();
    agent.tick_with_distance(12.0, 1.0 / 60.0);
    println!("far: {}", agent.tree.active_name());
    agent.tick_with_distance(4.0, 1.0 / 60.0);
    println!("near: {}", agent.tree.active_name());
}
