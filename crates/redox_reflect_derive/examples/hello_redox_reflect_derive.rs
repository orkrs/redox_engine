//! Hello example for `redox_reflect_derive` (F14-01).
//!
//! Run: `cargo run -p redox_reflect_derive --example hello_redox_reflect_derive --release`

#![allow(clippy::unwrap_used)]

use redox_reflect::{Reflect, ReflectValue};

#[derive(Reflect)]
struct Character {
    health: f32,
    alive: bool,
}

fn main() {
    let schema = Character::reflect_schema();
    println!("type = {}", Character::type_name());
    println!("fields = {}", schema.fields.len());
    for field in &schema.fields {
        println!("  {} : {}", field.name, field.type_name);
    }
    let value = Character {
        health: 42.0,
        alive: true,
    }
    .to_value();
    println!(
        "health now = {:?}",
        value.field("health").and_then(|v| v.as_f32())
    );
    let _ = ReflectValue::f32(0.0);
}
