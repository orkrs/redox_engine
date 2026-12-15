//! Hello example for `redox_reflect` (F14-01).
//!
//! Run: `cargo run -p redox_reflect --example hello_redox_reflect --release`

#![allow(clippy::unwrap_used)]

use redox_reflect::ReflectValue;

fn main() {
    // ReflectValue is the schema-free value tree registries exchange.
    let value = ReflectValue::Struct {
        type_name: "Character".into(),
        fields: vec![
            ("health".into(), ReflectValue::f32(80.0)),
            ("name".into(), ReflectValue::String("fox".into())),
        ],
    };
    match &value {
        ReflectValue::Struct { type_name, .. } => println!("type = {type_name}"),
        _ => unreachable!("built a Struct above"),
    }
    println!(
        "health = {:?}",
        value.field("health").and_then(|v| v.as_f32())
    );
    if let Some(ReflectValue::String(name)) = value.field("name") {
        println!("name = {name}");
    }
}
