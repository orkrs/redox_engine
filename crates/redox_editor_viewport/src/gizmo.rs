//! Transform gizmo math: handle picking, drag planes, snap, bounds.
//!
//! ADR 0012 (F5-09): we ship our own gizmo instead of `transform-gizmo-egui`.
//! That crate is neither in the workspace lock nor in the offline registry
//! cache (>= egui 0.36 compatible builds), and the interaction model below
//! (ops bitmask per mode/handle, plane handles, local/world space, per-axis
//! snap arrays, bounds/flip) follows ImGuizmo's vocabulary closely enough
//! that adopting an external crate later only swaps the picking/drag core.

use redox_ecs::{Entity, World};
use redox_math::{Mat4, Quat, Transform, Vec3};
use redox_reflect::Reflect;
use redox_reflect::TypeRegistry;

/// What dragging the gizmo does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GizmoMode {
    /// Move along an axis or plane.
    #[default]
    Translate,
    /// Rotate around an axis.
    Rotate,
    /// Scale along an axis.
    Scale,
}

/// Axis (or plane) picked by the gizmo.
///
/// Kept as the coarse, mode-independent view of a [`GizmoHandle`] for
/// callers that only need "which axis family". New code should use handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GizmoAxis {
    /// The world X axis.
    #[default]
    X,
    /// The world Y axis.
    Y,
    /// The world Z axis.
    Z,
    /// Free movement in the screen plane.
    Screen,
}

/// A draggable gizmo handle: a single axis, a coordinate plane, the screen
/// plane, or the uniform-scale center cube (ImGuizmo vocabulary).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GizmoHandle {
    /// X axis.
    #[default]
    X,
    /// Y axis.
    Y,
    /// Z axis.
    Z,
    /// XY plane.
    XY,
    /// YZ plane.
    YZ,
    /// XZ plane.
    XZ,
    /// Screen-parallel plane through the entity (translate only).
    Screen,
    /// Center cube: uniform scale (scale mode only).
    Uniform,
}

impl GizmoHandle {
    /// Coarse axis-family view of this handle.
    pub fn axis(self) -> Option<GizmoAxis> {
        match self {
            GizmoHandle::X => Some(GizmoAxis::X),
            GizmoHandle::Y => Some(GizmoAxis::Y),
            GizmoHandle::Z => Some(GizmoAxis::Z),
            GizmoHandle::Screen => Some(GizmoAxis::Screen),
            GizmoHandle::XY | GizmoHandle::YZ | GizmoHandle::XZ | GizmoHandle::Uniform => None,
        }
    }
}

/// Gizmo reference space: world axes or the dragged entity's local axes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GizmoSpace {
    /// World-aligned axes/handles.
    #[default]
    World,
    /// Axes rotated by the dragged entity's rotation.
    Local,
}

/// Ops bitmask: which (mode, handle) combinations picking may return
/// (ImGuizmo-style). [`ALL_OPS`] enables everything.
pub const OP_TRANSLATE_X: u32 = 1 << 0;
/// See [`OP_TRANSLATE_X`].
pub const OP_TRANSLATE_Y: u32 = 1 << 1;
/// See [`OP_TRANSLATE_X`].
pub const OP_TRANSLATE_Z: u32 = 1 << 2;
/// See [`OP_TRANSLATE_X`].
pub const OP_TRANSLATE_XY: u32 = 1 << 3;
/// See [`OP_TRANSLATE_X`].
pub const OP_TRANSLATE_YZ: u32 = 1 << 4;
/// See [`OP_TRANSLATE_X`].
pub const OP_TRANSLATE_XZ: u32 = 1 << 5;
/// See [`OP_TRANSLATE_X`].
pub const OP_TRANSLATE_SCREEN: u32 = 1 << 6;
/// See [`OP_TRANSLATE_X`].
pub const OP_ROTATE_X: u32 = 1 << 7;
/// See [`OP_TRANSLATE_X`].
pub const OP_ROTATE_Y: u32 = 1 << 8;
/// See [`OP_TRANSLATE_X`].
pub const OP_ROTATE_Z: u32 = 1 << 9;
/// See [`OP_TRANSLATE_X`].
pub const OP_SCALE_X: u32 = 1 << 10;
/// See [`OP_TRANSLATE_X`].
pub const OP_SCALE_Y: u32 = 1 << 11;
/// See [`OP_TRANSLATE_X`].
pub const OP_SCALE_Z: u32 = 1 << 12;
/// See [`OP_TRANSLATE_X`].
pub const OP_SCALE_UNIFORM: u32 = 1 << 13;
/// Every gizmo operation enabled.
pub const ALL_OPS: u32 = (1 << 14) - 1;

/// Snapping settings for gizmo drags.
#[derive(Clone, Debug)]
pub struct GridSettings {
    /// Whether snapping is on.
    pub enabled: bool,
    /// Translation snap steps per world axis (x, y, z); a step <= 0 disables
    /// snapping on that axis. Drag offsets snap component-wise.
    pub step: [f32; 3],
    /// Rotation snap step in degrees.
    pub angle_step: f32,
    /// Scale factor snap step (factors snap to multiples of this value).
    pub scale_step: f32,
}

impl Default for GridSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            step: [0.5, 0.5, 0.5],
            angle_step: 15.0,
            scale_step: 0.1,
        }
    }
}

/// Gizmo mode and the state of the drag in progress.
#[derive(Clone, Debug)]
pub struct GizmoState {
    /// Current mode.
    pub mode: GizmoMode,
    /// Handle being dragged, if a drag is active.
    pub handle: Option<GizmoHandle>,
    /// Handle under the pointer (hover highlight), when not dragging.
    pub hovered: Option<GizmoHandle>,
    /// Reference space for axes/handles.
    pub space: GizmoSpace,
    /// Ops bitmask restricting which handles picking may return.
    pub ops: u32,
    /// World-space point where the drag started (on the drag plane).
    pub drag_start: Option<Vec3>,
    /// Transform of the entity when the drag started.
    pub entity_start: Option<Transform>,
    /// Snapping settings.
    pub grid: GridSettings,
    /// Lower translation bounds applied by `dragged_transform`, if set.
    pub bounds_min: Option<Vec3>,
    /// Upper translation bounds applied by `dragged_transform`, if set.
    pub bounds_max: Option<Vec3>,
    /// `(min, max)` clamp for resulting scale components (magnitude).
    pub scale_limits: (f32, f32),
    /// Whether scale may cross zero (mirror) instead of clamping positive.
    pub allow_flip: bool,
}

impl Default for GizmoState {
    fn default() -> Self {
        Self::new()
    }
}

impl GizmoState {
    /// Creates an idle gizmo in translate mode with snapping on (0.5 units,
    /// 15 degrees, 0.1 scale factor) and every operation enabled.
    pub fn new() -> Self {
        Self {
            mode: GizmoMode::Translate,
            handle: None,
            hovered: None,
            space: GizmoSpace::World,
            ops: ALL_OPS,
            drag_start: None,
            entity_start: None,
            grid: GridSettings {
                enabled: true,
                step: [0.5, 0.5, 0.5],
                angle_step: 15.0,
                scale_step: 0.1,
            },
            bounds_min: None,
            bounds_max: None,
            scale_limits: (MIN_SCALE_FACTOR, f32::MAX),
            allow_flip: false,
        }
    }

    /// Coarse axis of the active handle, for legacy callers.
    pub fn axis(&self) -> Option<GizmoAxis> {
        self.handle.and_then(GizmoHandle::axis)
    }

    /// Whether picking may return `handle` in the current mode + ops mask.
    fn op_allowed(&self, handle: GizmoHandle) -> bool {
        let bit = match (self.mode, handle) {
            (GizmoMode::Translate, GizmoHandle::X) => OP_TRANSLATE_X,
            (GizmoMode::Translate, GizmoHandle::Y) => OP_TRANSLATE_Y,
            (GizmoMode::Translate, GizmoHandle::Z) => OP_TRANSLATE_Z,
            (GizmoMode::Translate, GizmoHandle::XY) => OP_TRANSLATE_XY,
            (GizmoMode::Translate, GizmoHandle::YZ) => OP_TRANSLATE_YZ,
            (GizmoMode::Translate, GizmoHandle::XZ) => OP_TRANSLATE_XZ,
            (GizmoMode::Translate, GizmoHandle::Screen) => OP_TRANSLATE_SCREEN,
            (GizmoMode::Rotate, GizmoHandle::X) => OP_ROTATE_X,
            (GizmoMode::Rotate, GizmoHandle::Y) => OP_ROTATE_Y,
            (GizmoMode::Rotate, GizmoHandle::Z) => OP_ROTATE_Z,
            (GizmoMode::Scale, GizmoHandle::X) => OP_SCALE_X,
            (GizmoMode::Scale, GizmoHandle::Y) => OP_SCALE_Y,
            (GizmoMode::Scale, GizmoHandle::Z) => OP_SCALE_Z,
            (GizmoMode::Scale, GizmoHandle::Uniform) => OP_SCALE_UNIFORM,
            _ => return false,
        };
        self.ops & bit != 0
    }

    /// Axis directions in the current space for an entity with `rotation`.
    fn axis_dirs(&self, rotation: Quat) -> (Vec3, Vec3, Vec3) {
        match self.space {
            GizmoSpace::World => (Vec3::X, Vec3::Y, Vec3::Z),
            GizmoSpace::Local => (rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::Z),
        }
    }

    /// Normal of the plane the drag moves in, per handle.
    fn drag_plane_normal(&self, handle: GizmoHandle, camera_forward: Vec3, rotation: Quat) -> Vec3 {
        let (x, y, z) = self.axis_dirs(rotation);
        match handle {
            GizmoHandle::XY => z,
            GizmoHandle::YZ => x,
            GizmoHandle::XZ => y,
            _ => camera_forward,
        }
    }

    /// Picks the gizmo handle under `ray_origin`/`ray_dir` around `origin`
    /// (the entity position), honoring mode, space and the ops mask.
    /// `None` when the ray misses every enabled handle.
    ///
    /// Scoring is ray-to-geometry distance (the 3D analogue of ImGuizmo's
    /// screen-space distance): axes score their line-to-segment distance
    /// (accepted under 0.35), plane handles score ~0 when the ray hits the
    /// plane rectangle, and the center sphere scores its ray-to-origin
    /// distance with a small bonus so the center cube wins at the origin.
    /// Ties resolve axes > planes > center by evaluation order.
    pub fn pick_handle(
        &self,
        ray_origin: Vec3,
        ray_dir: Vec3,
        origin: Vec3,
        rotation: Quat,
    ) -> Option<GizmoHandle> {
        let ray_dir = ray_dir.normalize_or_zero();
        if ray_dir == Vec3::ZERO {
            return None;
        }
        let (ax, ay, az) = self.axis_dirs(rotation);
        let mut best: Option<(GizmoHandle, f32)> = None;
        let mut consider = |handle: GizmoHandle, score: f32| {
            // Epsilon: exact ties (ray through the origin crosses every axis
            // at s=0) keep the earliest candidate instead of float dust.
            if best.is_none_or(|b| score < b.1 - 1e-6) {
                best = Some((handle, score));
            }
        };
        // Axes (every mode): line-to-segment distance within reach. An axis
        // crossed far from the origin (s > center radius) outranks the
        // center sphere even when the ray also passes through the center
        // (collinear view), so remember that case for the center check.
        let mut axis_far_crossing = false;
        for (handle, dir) in [
            (GizmoHandle::X, ax),
            (GizmoHandle::Y, ay),
            (GizmoHandle::Z, az),
        ] {
            if !self.op_allowed(handle) {
                continue;
            }
            let (dist, s, t_cross) =
                ray_segment_distance(ray_origin, ray_dir, origin, dir, AXIS_REACH);
            if dist < 0.35 {
                // Far crossing: the ray meets the axis well past the origin
                // (deeper than the center from this camera) — the axis, not
                // the center sphere, is what the user aimed at.
                let t_center = (origin - ray_origin).dot(ray_dir);
                if dist < 0.05 && s > 0.45 && t_cross > t_center + 0.1 {
                    axis_far_crossing = true;
                }
                consider(handle, dist);
            }
        }
        // Center sphere: screen-plane translate / uniform scale.
        let center_dist = || -> Option<f32> {
            let t = (origin - ray_origin).dot(ray_dir);
            if t < 0.0 {
                return None;
            }
            let closest = ray_origin + ray_dir * t;
            let d = (closest - origin).length();
            (d < 0.45).then_some(d)
        };
        if self.mode == GizmoMode::Translate {
            // Coordinate planes: hitting the rectangle scores ~0 (with a
            // small penalty so exact axis crossings stay with the axis).
            for (handle, normal, u_dir, v_dir) in [
                (GizmoHandle::XY, az, ax, ay),
                (GizmoHandle::YZ, ax, ay, az),
                (GizmoHandle::XZ, ay, ax, az),
            ] {
                if !self.op_allowed(handle) {
                    continue;
                }
                if let Some(p) = ray_plane_intersect(ray_origin, ray_dir, origin, normal) {
                    let rel = p - origin;
                    if rel.dot(u_dir).abs() <= 1.2 && rel.dot(v_dir).abs() <= 1.2 {
                        consider(handle, 0.05);
                    }
                }
            }
            if self.op_allowed(GizmoHandle::Screen)
                && !axis_far_crossing
                && let Some(dist) = center_dist()
            {
                consider(GizmoHandle::Screen, dist - 0.1);
            }
        }
        if self.mode == GizmoMode::Scale
            && self.op_allowed(GizmoHandle::Uniform)
            && !axis_far_crossing
            && let Some(dist) = center_dist()
        {
            consider(GizmoHandle::Uniform, dist - 0.1);
        }
        best.map(|(handle, _)| handle)
    }

    /// Starts a drag from the mouse ray: picks a handle (honoring mode,
    /// space and ops) and anchors the drag plane. Returns `false` on a miss.
    pub fn start_drag(
        &mut self,
        ray_origin: Vec3,
        ray_dir: Vec3,
        entity_pos: Vec3,
        transform: Transform,
        camera_forward: Vec3,
    ) -> bool {
        let Some(handle) = self.pick_handle(ray_origin, ray_dir, entity_pos, transform.rotation)
        else {
            return false;
        };
        let normal = self.drag_plane_normal(handle, camera_forward, transform.rotation);
        let Some(pt) = ray_plane_intersect(ray_origin, ray_dir, entity_pos, normal) else {
            return false;
        };
        self.handle = Some(handle);
        self.drag_start = Some(pt);
        self.entity_start = Some(transform);
        true
    }

    /// Offset for the current mouse ray, snapped per-axis to the grid when
    /// enabled; `None` without an active drag.
    ///
    /// Axis handles project the drag onto the handle axis (space-aware);
    /// plane handles keep the delta inside their plane; `Screen`/`Uniform`
    /// return the raw camera-plane delta (uniform magnitude is read from
    /// its length in `dragged_transform`).
    pub fn update_drag(
        &self,
        ray_origin: Vec3,
        ray_dir: Vec3,
        entity_pos: Vec3,
        camera_forward: Vec3,
    ) -> Option<Vec3> {
        let handle = self.handle?;
        let start = self.drag_start?;
        let rotation = self
            .entity_start
            .map(|t| t.rotation)
            .unwrap_or(Quat::IDENTITY);
        let (ax, ay, az) = self.axis_dirs(rotation);
        let normal = self.drag_plane_normal(handle, camera_forward, rotation);
        let cur = ray_plane_intersect(ray_origin, ray_dir, entity_pos, normal)?;
        let delta = cur - start;
        let mut offset = match handle {
            GizmoHandle::X => ax * delta.dot(ax),
            GizmoHandle::Y => ay * delta.dot(ay),
            GizmoHandle::Z => az * delta.dot(az),
            GizmoHandle::XY => delta - az * delta.dot(az),
            GizmoHandle::YZ => delta - ax * delta.dot(ax),
            GizmoHandle::XZ => delta - ay * delta.dot(ay),
            GizmoHandle::Screen | GizmoHandle::Uniform => delta,
        };
        if self.grid.enabled {
            offset = snap_offset(offset, &self.grid.step);
        }
        Some(offset)
    }

    /// Applies the drag `offset` to `entity` according to the gizmo mode and records an undo step.
    pub fn apply_drag(
        &self,
        world: &mut World,
        entity: Entity,
        offset: Vec3,
        _registry: &TypeRegistry,
        undo: &mut redox_editor_core::undo::UndoStack,
    ) {
        if let Some(start) = self.entity_start {
            let new_transform = self.dragged_transform(start, offset);
            // Record undo
            let old_val = world
                .get_component::<Transform>(entity)
                .map(|t| t.to_value());
            if let Some(old_val) = old_val {
                let guid = redox_editor_core::GuidResolver::ensure(world, entity);
                let new_val = new_transform.to_value();
                undo.push(redox_editor_core::undo::UndoCommand::SetComponent {
                    guid,
                    type_name: "Transform".into(),
                    before: Some(old_val),
                    after: Some(new_val),
                });
            }
            if let Some(t) = world.get_component_mut::<Transform>(entity) {
                *t = new_transform;
            }
        }
    }

    /// World direction of the active axis handle in the current space
    /// (Y when no axis handle, a plane, or the screen plane is active).
    fn axis_direction(&self, rotation: Quat) -> Vec3 {
        let (ax, ay, az) = self.axis_dirs(rotation);
        match self.handle {
            Some(GizmoHandle::X) => ax,
            Some(GizmoHandle::Z) => az,
            _ => ay,
        }
    }

    /// Clamps one resulting scale component to [`Self::scale_limits`],
    /// preserving sign only when flipping is allowed.
    fn limit_scale_component(&self, value: f32) -> f32 {
        let (min, max) = self.scale_limits;
        if self.allow_flip {
            let mag = value.abs().clamp(min.max(0.0), max);
            if value < 0.0 { -mag } else { mag }
        } else {
            value.clamp(min.max(0.0), max)
        }
    }

    /// Snaps a scale factor to `grid.scale_step` multiples when enabled.
    fn snap_scale_factor(&self, factor: f32) -> f32 {
        let step = self.grid.scale_step;
        if self.grid.enabled && step > 0.0 {
            (factor / step).round() * step
        } else {
            factor
        }
    }

    /// Transform produced by dragging `start` by `offset` (the handle-shaped
    /// drag delta from [`Self::update_drag`]).
    ///
    /// Translate: adds the offset, clamped to `bounds_min`/`bounds_max` when
    /// both are set. Rotate: spins about the handle axis in the current
    /// space, 1 world unit of drag = 1 radian, snapped to `grid.angle_step`.
    /// Scale: axis handles scale only their local component by
    /// `1 + offset·axis * 0.5` (snapped/limited); the uniform handle scales
    /// every component by path length. Resulting components clamp to
    /// `scale_limits`; sign survives only with `allow_flip`.
    pub fn dragged_transform(&self, start: Transform, offset: Vec3) -> Transform {
        let mut out = start;
        let axis_dir = self.axis_direction(start.rotation);
        match self.mode {
            GizmoMode::Translate => {
                out.translation += offset;
                if let (Some(min), Some(max)) = (self.bounds_min, self.bounds_max) {
                    out.translation = out.translation.clamp(min, max);
                }
            }
            GizmoMode::Scale => match self.handle {
                Some(GizmoHandle::Uniform) | None => {
                    let factor = self.snap_scale_factor(1.0 + offset.length() * 0.5);
                    out.scale = Vec3::new(
                        self.limit_scale_component(out.scale.x * factor),
                        self.limit_scale_component(out.scale.y * factor),
                        self.limit_scale_component(out.scale.z * factor),
                    );
                }
                Some(_) => {
                    let factor = self.snap_scale_factor(1.0 + offset.dot(axis_dir) * 0.5);
                    let idx = match self.handle {
                        Some(GizmoHandle::X) => 0,
                        Some(GizmoHandle::Z) => 2,
                        _ => 1,
                    };
                    let components = [out.scale.x, out.scale.y, out.scale.z];
                    let scaled = self.limit_scale_component(components[idx] * factor);
                    match idx {
                        0 => out.scale.x = scaled,
                        2 => out.scale.z = scaled,
                        _ => out.scale.y = scaled,
                    }
                }
            },
            GizmoMode::Rotate => {
                let angle = snap_angle(offset.dot(axis_dir), &self.grid);
                out.rotation = Quat::from_axis_angle(axis_dir, angle) * start.rotation;
            }
        }
        out
    }

    /// Ends the drag and forgets its start state (hover is kept).
    pub fn end_drag(&mut self) {
        self.handle = None;
        self.drag_start = None;
        self.entity_start = None;
    }
}

/// Smallest uniform scale multiplier a single drag may apply.
const MIN_SCALE_FACTOR: f32 = 0.01;

/// Reach of an axis handle segment for picking (matches the drawn length).
const AXIS_REACH: f32 = 1.5;

/// Distance between a unit-direction ray and the segment
/// `seg_origin + t * seg_dir` for `t` in `[0, seg_len]`, plus the clamped
/// segment parameter of the closest point and the ray parameter there.
fn ray_segment_distance(
    ray_origin: Vec3,
    ray_dir: Vec3,
    seg_origin: Vec3,
    seg_dir: Vec3,
    seg_len: f32,
) -> (f32, f32, f32) {
    let w0 = ray_origin - seg_origin;
    let b = ray_dir.dot(seg_dir);
    let denom = 1.0 - b * b;
    let (seg_point, s) = if denom.abs() < 1e-6 {
        // Parallel: probe start/middle/end; on ties prefer the larger `s`
        // (a collinear ray overlaps the whole segment — the far crossing is
        // the informative one for the center-vs-axis precedence rule).
        let mut best: Option<(f32, Vec3, f32)> = None;
        for s in [0.0, seg_len * 0.5, seg_len] {
            let point = seg_origin + seg_dir * s;
            let t = (point - ray_origin).dot(ray_dir).max(0.0);
            let dist = (ray_origin + ray_dir * t - point).length();
            // Strictly closer wins; equal distance (within float dust from
            // rotation matrices) prefers the larger `s`.
            if best
                .as_ref()
                .is_none_or(|(d, _, bs)| dist < *d - 1e-6 || (dist <= *d + 1e-6 && s > *bs))
            {
                best = Some((dist, point, s));
            }
        }
        let (_, point, s) = best.expect("three candidates evaluated");
        (point, s)
    } else {
        let d = ray_dir.dot(w0);
        let e = seg_dir.dot(w0);
        let s = ((e - b * d) / denom).clamp(0.0, seg_len);
        (seg_origin + seg_dir * s, s)
    };
    let t = (seg_point - ray_origin).dot(ray_dir).max(0.0);
    ((ray_origin + ray_dir * t - seg_point).length(), s, t)
}

/// Snaps `angle_rad` to the grid's `angle_step` (degrees) when snapping is enabled.
fn snap_angle(angle_rad: f32, grid: &GridSettings) -> f32 {
    let step = grid.angle_step.to_radians();
    if grid.enabled && step > f32::EPSILON {
        (angle_rad / step).round() * step
    } else {
        angle_rad
    }
}

/// Component-wise snap with per-axis steps; a non-positive step leaves its
/// component untouched.
fn snap_offset(offset: Vec3, step: &[f32; 3]) -> Vec3 {
    let snap = |value: f32, step: f32| {
        if step > 0.001 {
            (value / step).round() * step
        } else {
            value
        }
    };
    Vec3::new(
        snap(offset.x, step[0]),
        snap(offset.y, step[1]),
        snap(offset.z, step[2]),
    )
}

/// Parameter along the ray of its closest approach to the axis line; `None` when they are parallel
/// or the point is behind the ray origin.
pub fn ray_intersect_axis(
    ray_origin: Vec3,
    ray_dir: Vec3,
    axis_origin: Vec3,
    axis_dir: Vec3,
) -> Option<f32> {
    // Closest distance between two lines
    let w0 = ray_origin - axis_origin;
    let a = ray_dir.dot(ray_dir);
    let b = ray_dir.dot(axis_dir);
    let c = axis_dir.dot(axis_dir);
    let d = ray_dir.dot(w0);
    let e = axis_dir.dot(w0);
    let denom = a * c - b * b;
    if denom.abs() < 1e-6 {
        return None;
    }
    let t = (b * e - c * d) / denom;
    if t < 0.0 { None } else { Some(t) }
}
/// Point where the ray hits the plane; `None` when parallel or behind the ray origin.
pub fn ray_plane_intersect(
    ray_origin: Vec3,
    ray_dir: Vec3,
    plane_point: Vec3,
    plane_normal: Vec3,
) -> Option<Vec3> {
    let denom = plane_normal.dot(ray_dir);
    if denom.abs() < 1e-6 {
        return None;
    }
    let t = (plane_point - ray_origin).dot(plane_normal) / denom;
    if t < 0.0 {
        None
    } else {
        Some(ray_origin + ray_dir * t)
    }
}
/// Projects a world position to viewport pixels (x, y) with NDC depth in z; `None` when the
/// clip-space w is zero.
pub fn screen_project(pos: Vec3, view_proj: Mat4, viewport_size: (u32, u32)) -> Option<Vec3> {
    let clip = view_proj * pos.extend(1.0);
    if clip.w.abs() < 1e-6 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    Some(Vec3::new(
        (ndc.x * 0.5 + 0.5) * viewport_size.0 as f32,
        (1.0 - (ndc.y * 0.5 + 0.5)) * viewport_size.1 as f32,
        ndc.z,
    ))
}

/// Generate world ray from viewport UV (0-1) and camera matrices
pub fn screen_ray(
    uv: redox_math::Vec2,
    view: Mat4,
    proj: Mat4,
    viewport_size: (u32, u32),
) -> (Vec3, Vec3) {
    // Convert UV to NDC
    let ndc_x = uv.x * 2.0 - 1.0;
    let ndc_y = 1.0 - uv.y * 2.0;
    let inv_view_proj = (proj * view).inverse();
    let near = inv_view_proj * Vec3::new(ndc_x, ndc_y, 0.0).extend(1.0);
    let far = inv_view_proj * Vec3::new(ndc_x, ndc_y, 1.0).extend(1.0);
    let near_w = near.w;
    let far_w = far.w;
    let near_pos = near.truncate() / near_w;
    let far_pos = far.truncate() / far_w;
    let origin = near_pos;
    let dir = (far_pos - near_pos).normalize_or_zero();
    let _ = viewport_size;
    (origin, dir)
}

/// Focus camera on AABB (called on F)
pub fn focus_camera_on_aabb(
    camera: &mut crate::camera::EditorCamera,
    aabb_center: Vec3,
    aabb_size: f32,
) {
    let center = aabb_center;
    let dist = (aabb_size * 0.6).max(2.0) / (camera.fov_y * 0.5).tan();
    let dir = (camera.eye - center).normalize_or_zero();
    let dir = if dir.length_squared() < 1e-6 {
        Vec3::new(0.0, 0.3, 1.0).normalize()
    } else {
        dir
    };
    camera.eye = center + dir * dist;
}

#[cfg(test)]
mod tests {
    use super::*;
    use redox_ecs::World;
    use redox_editor_core::undo::UndoStack;
    use redox_math::{Transform, Vec3};
    use redox_reflect::TypeRegistry;
    #[test]
    fn gizmo_translate_with_snap() {
        let mut world = World::new();
        let mut registry = TypeRegistry::new();
        registry.register::<Transform>();
        let e = world.spawn();
        world.add_component(e, Transform::from_translation(Vec3::ZERO));
        let mut gizmo = GizmoState::new();
        gizmo.grid.enabled = true;
        gizmo.grid.step = [0.5, 0.5, 0.5];
        // Simulate drag from origin along X by 2.3 -> snapped to 2.5
        let start = Transform::from_translation(Vec3::ZERO);
        gizmo.entity_start = Some(start);
        gizmo.handle = Some(GizmoHandle::X);
        gizmo.drag_start = Some(Vec3::ZERO);
        gizmo.mode = GizmoMode::Translate;
        let mut undo = UndoStack::default();
        let offset = Vec3::new(2.3, 0.0, 0.0);
        // snapped offset should be 2.5
        let snapped = (offset / 0.5).round() * 0.5;
        gizmo.apply_drag(&mut world, e, snapped, &registry, &mut undo);
        let t = world.get_component::<Transform>(e).unwrap();
        assert!((t.translation.x - 2.5).abs() < 0.001);
        // Undo should revert
        assert!(undo.can_undo());
        undo.undo(&mut world, &registry);
        let t2 = world.get_component::<Transform>(e).unwrap();
        assert!(t2.translation.x.abs() < 0.001);
    }
    #[test]
    fn focus_camera_centers() {
        let mut cam = crate::camera::EditorCamera::default();
        cam.eye = Vec3::new(10.0, 10.0, 10.0);
        focus_camera_on_aabb(&mut cam, Vec3::ZERO, 2.0);
        // After focus, camera should be looking at origin, distance ~ 2.0 / tan(fov/2)
        let dir = (cam.eye - Vec3::ZERO).normalize();
        assert!(dir.length() > 0.9);
    }

    fn drag_state(mode: GizmoMode, handle: GizmoHandle, snap: bool) -> GizmoState {
        GizmoState {
            mode,
            handle: Some(handle),
            grid: GridSettings {
                enabled: snap,
                step: [0.5, 0.5, 0.5],
                angle_step: 15.0,
                scale_step: 0.1,
            },
            ..Default::default()
        }
    }

    #[test]
    fn rotate_spins_about_dragged_axis() {
        let g = drag_state(GizmoMode::Rotate, GizmoHandle::X, false);
        let out = g.dragged_transform(Transform::default(), Vec3::X * 0.5);
        let rotated = out.rotation * Vec3::Y;
        let expected = Quat::from_rotation_x(0.5) * Vec3::Y;
        assert!((rotated - expected).length() < 1.0e-5);
    }

    #[test]
    fn rotate_snaps_to_angle_step_in_degrees() {
        let g = drag_state(GizmoMode::Rotate, GizmoHandle::Y, true);
        // 0.27 rad = 15.47 deg snaps to 15 deg.
        let out = g.dragged_transform(Transform::default(), Vec3::Y * 0.27);
        let (_, angle) = out.rotation.to_axis_angle();
        assert!((angle.to_degrees() - 15.0).abs() < 1.0e-3);
    }

    #[test]
    fn scale_shrinks_when_dragged_against_axis() {
        let g = drag_state(GizmoMode::Scale, GizmoHandle::X, false);
        let grown = g.dragged_transform(Transform::default(), Vec3::X);
        let shrunk = g.dragged_transform(Transform::default(), -Vec3::X);
        assert!(grown.scale.x > 1.0);
        assert!(shrunk.scale.x < 1.0 && shrunk.scale.x > 0.0);
        // Axis scale touches only its own component now.
        assert_eq!(shrunk.scale.y, 1.0);
        assert_eq!(shrunk.scale.z, 1.0);
    }
}
