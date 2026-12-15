//! Hello example for `redox_editor_ui` (F14-01).
//!
//! Run: `cargo run -p redox_editor_ui --example hello_redox_editor_ui --release`

#![allow(clippy::unwrap_used)]

use redox_editor_ui::node_canvas::NodeCanvas;

fn main() {
    // Default canvas loads the patrol/chase demo tree.
    let mut canvas = NodeCanvas::default();
    canvas.load_patrol_chase();
    println!(
        "demo tree: {} nodes, {} edges, active = {:?}",
        canvas.graph.nodes.len(),
        canvas.graph.edges.len(),
        canvas.active_id
    );
    for edge in &canvas.graph.edges {
        println!("  edge {} -> {} ({})", edge.from, edge.to, edge.label);
    }
}
