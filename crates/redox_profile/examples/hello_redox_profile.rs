//! Hello example for `redox_profile` (F14-01).
//!
//! Run: `cargo run -p redox_profile --example hello_redox_profile --release`

#![allow(clippy::unwrap_used)]

fn main() {
    redox_profile::init();
    {
        let _zone = redox_profile::zone_named("hello-zone");
        println!("inside zone");
    }
    redox_profile::frame_mark();
    println!(
        "tracy running = {} connected = {}",
        redox_profile::is_running(),
        redox_profile::is_connected()
    );
    println!("(build with --features tracy and a Tracy server for traces; see docs/PROFILING.md)");
}
