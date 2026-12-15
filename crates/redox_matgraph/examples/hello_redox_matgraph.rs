//! Hello example for `redox_matgraph` (F14-01).
//!
//! Run: `cargo run -p redox_matgraph --example hello_redox_matgraph --release`

#![allow(clippy::unwrap_used)]

use redox_matgraph::codegen::{CodegenOptions, Features, Pass};
use redox_matgraph::graph::MaterialGraph;
use redox_matgraph::variant::compile_variant;

fn main() {
    // An empty graph is rejected with named errors; a valid graph lowers to WGSL.
    let graph = MaterialGraph {
        version: redox_matgraph::graph::FORMAT_VERSION,
        name: "hello".into(),
        nodes: Vec::new(),
    };
    match compile_variant(
        &graph,
        &CodegenOptions {
            pass: Pass::Main,
            features: Features::default(),
        },
    ) {
        Ok(variant) => println!("compiled {} chars of WGSL", variant.generated.wgsl.len()),
        Err(errors) => {
            println!(
                "empty graph rejected as expected ({} errors):",
                errors.len()
            );
            for e in &errors {
                println!("  {e}");
            }
        }
    }
}
