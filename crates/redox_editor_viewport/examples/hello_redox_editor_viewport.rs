//! Hello example for `redox_editor_viewport` (F14-01).
//!
//! Run: `cargo run -p redox_editor_viewport --example hello_redox_editor_viewport --release`

#![allow(clippy::unwrap_used)]

use redox_editor_viewport::{EditorCamera, GizmoState};

fn main() {
    let camera = EditorCamera::default();
    println!("camera: {camera:?}");
    let gizmo = GizmoState::new();
    println!("gizmo mode: {:?}", gizmo.mode);
}
