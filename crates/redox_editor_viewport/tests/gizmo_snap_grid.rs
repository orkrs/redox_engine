//! F5-09: gizmo picking/drag behavior through the public API — per-axis
//! snap arrays, ops mask, plane handles, local space, uniform scale,
//! bounds and flip limits. (Replaces the former tautological arithmetic
//! check, which never called the gizmo.)

use redox_editor_viewport::GizmoState;
use redox_editor_viewport::gizmo::{
    GizmoHandle, GizmoMode, GizmoSpace, OP_ROTATE_X, OP_TRANSLATE_XY,
};
use redox_math::{Quat, Transform, Vec3};

const EYE: Vec3 = Vec3::new(0.0, 0.0, 10.0);
const FWD: Vec3 = Vec3::new(0.0, 0.0, -1.0);

fn ray_through(point: Vec3) -> (Vec3, Vec3) {
    (EYE, (point - EYE).normalize())
}

fn at_origin() -> Transform {
    Transform::from_translation(Vec3::ZERO)
}

#[test]
fn snap_uses_per_axis_steps() {
    let mut gizmo = GizmoState::new();
    gizmo.grid.step = [0.5, 1.0, 2.0];
    gizmo.grid.enabled = true;

    // X axis: drag 2.3 units -> snapped by step_x (0.5) to 2.5.
    let (o, d) = ray_through(Vec3::new(1.3, 0.0, 0.0));
    assert!(gizmo.start_drag(o, d, Vec3::ZERO, at_origin(), FWD));
    assert_eq!(gizmo.handle, Some(GizmoHandle::X));
    let (o, d) = ray_through(Vec3::new(3.6, 0.0, 0.0));
    let offset = gizmo
        .update_drag(o, d, Vec3::ZERO, FWD)
        .expect("drag offset");
    assert!((offset.x - 2.5).abs() < 1e-3, "x snap: {offset:?}");
    assert!(offset.y.abs() < 1e-3 && offset.z.abs() < 1e-3);
    gizmo.end_drag();

    // Y axis: drag 3.9 units -> snapped by step_y (1.0) to 4.0.
    let (o, d) = ray_through(Vec3::new(0.0, 1.3, 0.0));
    assert!(gizmo.start_drag(o, d, Vec3::ZERO, at_origin(), FWD));
    assert_eq!(gizmo.handle, Some(GizmoHandle::Y));
    let (o, d) = ray_through(Vec3::new(0.0, 5.2, 0.0));
    let offset = gizmo
        .update_drag(o, d, Vec3::ZERO, FWD)
        .expect("drag offset");
    assert!((offset.y - 4.0).abs() < 1e-3, "y snap: {offset:?}");
}

#[test]
fn ops_mask_restricts_picking() {
    let mut gizmo = GizmoState::new();
    gizmo.mode = GizmoMode::Rotate;
    gizmo.ops = OP_ROTATE_X;

    let (o, d) = ray_through(Vec3::new(1.2, 0.0, 0.0));
    assert_eq!(
        gizmo.pick_handle(o, d, Vec3::ZERO, Quat::IDENTITY),
        Some(GizmoHandle::X)
    );
    let (o, d) = ray_through(Vec3::new(0.0, 1.2, 0.0));
    assert_eq!(
        gizmo.pick_handle(o, d, Vec3::ZERO, Quat::IDENTITY),
        None,
        "ROTATE_Y is masked out"
    );
}

#[test]
fn plane_handle_drags_within_the_plane() {
    let mut gizmo = GizmoState::new();
    gizmo.grid.enabled = false;
    gizmo.ops = OP_TRANSLATE_XY;

    let (o, d) = ray_through(Vec3::new(0.5, 0.5, 0.0));
    assert!(gizmo.start_drag(o, d, Vec3::ZERO, at_origin(), FWD));
    assert_eq!(gizmo.handle, Some(GizmoHandle::XY));

    let (o, d) = ray_through(Vec3::new(1.5, 2.5, 0.0));
    let offset = gizmo
        .update_drag(o, d, Vec3::ZERO, FWD)
        .expect("drag offset");
    assert!((offset.x - 1.0).abs() < 1e-3, "plane delta x: {offset:?}");
    assert!((offset.y - 2.0).abs() < 1e-3, "plane delta y: {offset:?}");
    assert!(offset.z.abs() < 1e-3, "no z leak: {offset:?}");
}

#[test]
fn local_space_rotates_the_picked_axis() {
    // Entity turned 90 degrees about Y: local X points along world -Z.
    // Camera sits off-axis so the local axis is draggable on screen.
    let eye = Vec3::new(6.0, 2.0, 10.0);
    let fwd = (Vec3::ZERO - eye).normalize();
    let ray = |p: Vec3| (eye, (p - eye).normalize());
    let rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let transform = Transform {
        rotation,
        ..Transform::default()
    };

    let mut gizmo = GizmoState::new();
    gizmo.grid.enabled = false;
    gizmo.space = GizmoSpace::Local;
    let (o, d) = ray(Vec3::new(0.0, 0.0, -1.2));
    assert_eq!(
        gizmo.pick_handle(o, d, Vec3::ZERO, rotation),
        Some(GizmoHandle::X),
        "local X tip is at world -Z"
    );
    assert!(gizmo.start_drag(o, d, Vec3::ZERO, transform, fwd));
    let (o, d) = ray(Vec3::new(0.0, 0.0, -3.4));
    let offset = gizmo
        .update_drag(o, d, Vec3::ZERO, fwd)
        .expect("drag offset");
    assert!(
        offset.z < -0.25,
        "drag runs along local X (world -Z): {offset:?}"
    );
    assert!(
        offset.x.abs() < 0.05,
        "no world-X component in local drag: {offset:?}"
    );

    // Same ray in world space must not resolve to the local X handle.
    gizmo.space = GizmoSpace::World;
    let (o, d) = ray(Vec3::new(0.0, 0.0, -1.2));
    assert_ne!(
        gizmo.pick_handle(o, d, Vec3::ZERO, rotation),
        Some(GizmoHandle::X),
        "world space has no handle at the local X tip"
    );
}

#[test]
fn uniform_scale_handle_grows_all_components() {
    let mut gizmo = GizmoState::new();
    gizmo.mode = GizmoMode::Scale;
    gizmo.grid.enabled = false;

    let (o, d) = ray_through(Vec3::ZERO);
    assert!(gizmo.start_drag(o, d, Vec3::ZERO, at_origin(), FWD));
    assert_eq!(gizmo.handle, Some(GizmoHandle::Uniform));

    let (o, d) = ray_through(Vec3::new(1.0, 0.0, 0.0));
    let offset = gizmo
        .update_drag(o, d, Vec3::ZERO, FWD)
        .expect("drag offset");
    let out = gizmo.dragged_transform(Transform::default(), offset);
    assert!(
        (out.scale.x - 1.5).abs() < 1e-3
            && (out.scale.y - 1.5).abs() < 1e-3
            && (out.scale.z - 1.5).abs() < 1e-3,
        "uniform factor 1.5 on all axes: {:?}",
        out.scale
    );
}

#[test]
fn bounds_clamp_translation() {
    let mut gizmo = GizmoState::new();
    gizmo.handle = Some(GizmoHandle::X);
    gizmo.bounds_min = Some(Vec3::splat(-1.0));
    gizmo.bounds_max = Some(Vec3::splat(1.0));

    let out = gizmo.dragged_transform(Transform::default(), Vec3::new(5.0, 0.0, 0.0));
    assert_eq!(out.translation.x, 1.0, "clamped to bounds_max");
    let out = gizmo.dragged_transform(Transform::default(), Vec3::new(-5.0, 0.0, 0.0));
    assert_eq!(out.translation.x, -1.0, "clamped to bounds_min");
}

#[test]
fn scale_limits_and_flip() {
    let mut gizmo = GizmoState::new();
    gizmo.mode = GizmoMode::Scale;
    gizmo.handle = Some(GizmoHandle::X);
    gizmo.grid.enabled = false;
    gizmo.scale_limits = (0.1, 2.0);

    // Huge growth clamps at the max limit.
    let out = gizmo.dragged_transform(Transform::default(), Vec3::new(100.0, 0.0, 0.0));
    assert_eq!(out.scale.x, 2.0);

    // Without flip, dragging far against the axis floors at the min (positive).
    let out = gizmo.dragged_transform(Transform::default(), Vec3::new(-100.0, 0.0, 0.0));
    assert_eq!(out.scale.x, 0.1);

    // With flip, the component mirrors (negative) instead of clamping positive.
    gizmo.allow_flip = true;
    let out = gizmo.dragged_transform(Transform::default(), Vec3::new(-4.0, 0.0, 0.0));
    assert!(out.scale.x < 0.0, "flip keeps the sign: {:?}", out.scale);
    assert!(out.scale.x.abs() >= 0.1);
}
