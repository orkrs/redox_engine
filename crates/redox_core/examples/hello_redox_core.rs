//! Hello example for `redox_core` (F14-01).
//!
//! Run: `cargo run -p redox_core --example hello_redox_core --release`

#![allow(clippy::unwrap_used)]

use redox_core::dispatcher::{Dispatcher, Stage};
use redox_ecs::World;

fn main() {
    let mut dispatcher: Dispatcher<Vec<&'static str>> = Dispatcher::new();
    dispatcher.add_system(Stage::Update, |_, log| log.push("first"));
    dispatcher.add_system(Stage::Update, |_, log| log.push("second"));
    dispatcher.add_system_if(Stage::Update, |_, _| false, |_, log| log.push("skipped"));

    let mut world = World::new();
    let mut log = Vec::new();
    dispatcher.run(&mut world, &mut log);
    println!("ran: {log:?}");
    assert_eq!(log, ["first", "second"]);
}
