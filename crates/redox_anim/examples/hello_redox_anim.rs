//! Hello example for `redox_anim` (F14-01).
//!
//! Run: `cargo run -p redox_anim --example hello_redox_anim --release`

#![allow(clippy::unwrap_used)]

use redox_anim::procedural::demo_rig;

fn main() {
    let model = demo_rig();
    println!("bones = {}", model.skeleton.len());
    println!("clips = {}", model.clips.len());
    let clip = &model.clips[0];
    let pose = clip.sample(&model.skeleton, 0.5, true);
    println!(
        "sample '{}' at 0.5s: {} bone transforms",
        clip.name,
        pose.bones.len()
    );
    let world_pose = redox_anim::Pose::from_local(&model.skeleton, &pose);
    let matrices = world_pose.skin_matrices(&model.skeleton);
    println!("skin matrices = {}", matrices.len());
}
