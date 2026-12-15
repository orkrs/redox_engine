//! Hello example for `redox_script` (F14-01).
//!
//! Run: `cargo run -p redox_script --example hello_redox_script --release`

#![allow(clippy::unwrap_used)]

use redox_script::{ScriptConfig, ScriptRuntime};

fn main() {
    let runtime = ScriptRuntime::new(ScriptConfig::default());
    println!("script runtime ready (wasmi host); see redox_script_sdk hello_wasm for a guest");
    drop(runtime);
}
