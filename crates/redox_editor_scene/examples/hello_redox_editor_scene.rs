//! Hello example for `redox_editor_scene` (F14-01).
//!
//! Run: `cargo run -p redox_editor_scene --example hello_redox_editor_scene --release`

#![allow(clippy::unwrap_used)]

use redox_editor_scene::{SCENE_FORMAT_VERSION, SceneFile};

fn main() {
    let scene = SceneFile {
        format_version: SCENE_FORMAT_VERSION,
        name: "hello".into(),
        entities: Vec::new(),
    };
    println!(
        "scene '{}' at format v{} (current v{}), {} entities",
        scene.name,
        scene.format_version,
        SCENE_FORMAT_VERSION,
        scene.entities.len()
    );
}
