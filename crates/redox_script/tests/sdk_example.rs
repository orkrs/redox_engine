//! Runs the Rust example of `redox_script_sdk` (`examples/hello_wasm.rs`) built for `wasm32`.
//!
//! The module is `target/wasm32-unknown-unknown/release/examples/hello_wasm.wasm`, written by
//! `cargo build -p redox_script_sdk --example hello_wasm --target wasm32-unknown-unknown --release`.
//! Without the file the test returns early (local workspace runs without the wasm target);
//! with `REDOX_REQUIRE_HELLO_WASM=1` (the CI `script-sdk-wasm` job) a missing file panics
//! instead of silently passing (F6-01).

#![allow(clippy::unwrap_used)]

use redox_script::{ScriptConfig, ScriptRuntime};

const HELLO_WASM: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../target/wasm32-unknown-unknown/release/examples/hello_wasm.wasm"
);

#[test]
fn sdk_hello_wasm_guest_takes_a_coin_once_and_spawns_a_sparkle() {
    let Ok(bytes) = std::fs::read(HELLO_WASM) else {
        if std::env::var_os("REDOX_REQUIRE_HELLO_WASM").is_some() {
            panic!(
                "REDOX_REQUIRE_HELLO_WASM is set but {HELLO_WASM} is missing; \
                 build it first: cargo build -p redox_script_sdk --example hello_wasm \
                 --target wasm32-unknown-unknown --release"
            );
        }
        return;
    };
    let mut runtime = ScriptRuntime::new(ScriptConfig::default());
    let id = runtime.instantiate(&bytes).unwrap();
    // The player stands on coin 0 at (2, 0).
    runtime.set_input(id, "px", 2.0);
    runtime.set_input(id, "pz", 0.0);
    runtime.set_input(id, "radius", 0.5);
    runtime.update(id, 1.0 / 60.0).unwrap();

    let events = runtime.take_events(id);
    assert_eq!(events.len(), 1, "one coin taken: {events:?}");
    assert_eq!(events[0].name, "coin");
    assert_eq!(events[0].value, 0.0);

    let commands = runtime.take_commands(id);
    assert_eq!(commands.len(), 1, "one sparkle spawned: {commands:?}");
    assert_eq!(commands[0].name, "sys.spawn.sparkle");
    assert_eq!(commands[0].args, [2.0, 0.0, 0.0]);

    // The taken coin never fires again.
    runtime.update(id, 1.0 / 60.0).unwrap();
    assert!(runtime.take_events(id).is_empty());
}
