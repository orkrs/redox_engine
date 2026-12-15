//! Hello example for `redox_math` (F14-01).
//!
//! Run: `cargo run -p redox_math --example hello_redox_math --release`

#![allow(clippy::unwrap_used)]

use redox_math::{Mat4, Quat, Vec3};

fn main() {
    let a = Vec3::new(1.0, 2.0, 3.0);
    let b = Vec3::new(4.0, 5.0, 6.0);
    println!("dot = {}", a.dot(b));
    println!("cross = {:?}", a.cross(b));
    let rotated = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * Vec3::X;
    println!("rotated X by 90° around Y = {rotated:?}");
    let model = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0));
    println!(
        "translated origin = {:?}",
        model.transform_point3(Vec3::ZERO)
    );
}
