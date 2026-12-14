//! CPU-side overlay geometry and coordinate helpers for the viewport.

use crate::gizmo::{GizmoHandle, GizmoMode, GizmoSpace};
use redox_math::{Quat, Vec3};

/// Build grid + world axes lines (gizmo handles are [`build_gizmo_lines`]).
pub fn build_editor_overlay_lines(cell_size: f32) -> Vec<(Vec3, Vec3, [f32; 4])> {
    let mut lines = Vec::new();
    let half = 3.0 * cell_size;
    let grid_col = [0.25, 0.28, 0.32, 0.85];
    let axis_x = [0.85, 0.25, 0.25, 1.0];
    let axis_z = [0.25, 0.45, 0.95, 1.0];
    for i in -3..=3 {
        let p = i as f32 * cell_size;
        let col = if i == 0 { axis_x } else { grid_col };
        lines.push((Vec3::new(-half, 0.0, p), Vec3::new(half, 0.0, p), col));
        let col = if i == 0 { axis_z } else { grid_col };
        lines.push((Vec3::new(p, 0.0, -half), Vec3::new(p, 0.0, half), col));
    }
    lines.push((Vec3::ZERO, Vec3::Y * half * 0.35, [0.25, 0.9, 0.35, 1.0]));
    lines
}

/// Gizmo handle lines at `origin`, oriented by entity `rotation` in
/// `space` (F5-09): axis arrows for every mode, coordinate-plane outlines
/// in translate mode, and the uniform-scale center cube in scale mode.
/// `hovered`/`active` handles render brighter (lines are 1px, so color is
/// the hover affordance).
pub fn build_gizmo_lines(
    origin: Vec3,
    rotation: Quat,
    space: GizmoSpace,
    mode: GizmoMode,
    hovered: Option<GizmoHandle>,
    active: Option<GizmoHandle>,
) -> Vec<(Vec3, Vec3, [f32; 4])> {
    let dirs = match space {
        GizmoSpace::World => (Vec3::X, Vec3::Y, Vec3::Z),
        GizmoSpace::Local => (rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::Z),
    };
    let axes = [
        (GizmoHandle::X, dirs.0, [1.0, 0.2, 0.2, 1.0]),
        (GizmoHandle::Y, dirs.1, [0.25, 1.0, 0.35, 1.0]),
        (GizmoHandle::Z, dirs.2, [0.3, 0.55, 1.0, 1.0]),
    ];
    let color_for = |handle: GizmoHandle, base: [f32; 4]| -> [f32; 4] {
        if active == Some(handle) {
            [1.0, 1.0, 1.0, 1.0]
        } else if hovered == Some(handle) {
            base.map(|c| (c * 1.5).min(1.0))
        } else {
            base
        }
    };
    let mut lines = Vec::new();
    let len = 1.35;
    let tip = 0.18;
    for (handle, dir, base) in axes {
        let col = color_for(handle, base);
        let tip_pos = origin + dir * len;
        lines.push((origin, tip_pos, col));
        // Arrowhead: two ticks leaning back toward the second axis.
        let lean = match handle {
            GizmoHandle::X => dirs.1,
            GizmoHandle::Y => dirs.0,
            _ => dirs.1,
        };
        let back = tip_pos - dir * tip + lean * tip * 0.5;
        lines.push((tip_pos, back, col));
    }

    if mode == GizmoMode::Translate {
        let half = 0.9;
        for (handle, u, v) in [
            (GizmoHandle::XY, dirs.0, dirs.1),
            (GizmoHandle::YZ, dirs.1, dirs.2),
            (GizmoHandle::XZ, dirs.0, dirs.2),
        ] {
            let col = color_for(handle, [0.55, 0.55, 0.55, 0.9]);
            let corners = [
                origin - u * half - v * half,
                origin + u * half - v * half,
                origin + u * half + v * half,
                origin - u * half + v * half,
            ];
            for i in 0..4 {
                lines.push((corners[i], corners[(i + 1) % 4], col));
            }
        }
    }
    if mode == GizmoMode::Scale {
        let col = color_for(GizmoHandle::Uniform, [0.9, 0.9, 0.9, 1.0]);
        lines.extend(ghost_cube_lines_rotated(origin, rotation, space, 0.35, col));
    }
    lines
}

/// Cube outline rotated into gizmo space (uniform-scale handle visual).
fn ghost_cube_lines_rotated(
    center: Vec3,
    rotation: Quat,
    space: GizmoSpace,
    h: f32,
    color: [f32; 4],
) -> Vec<(Vec3, Vec3, [f32; 4])> {
    let rot = match space {
        GizmoSpace::World => Quat::IDENTITY,
        GizmoSpace::Local => rotation,
    };
    let c = [
        Vec3::new(-h, -h, -h),
        Vec3::new(h, -h, -h),
        Vec3::new(h, -h, h),
        Vec3::new(-h, -h, h),
        Vec3::new(-h, h, -h),
        Vec3::new(h, h, -h),
        Vec3::new(h, h, h),
        Vec3::new(-h, h, h),
    ]
    .map(|p| center + rot * p);
    let edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    edges
        .into_iter()
        .map(|(a, b)| (c[a], c[b], color))
        .collect()
}

/// Triangle edge wireframe for a resolved mesh instance.
pub fn mesh_wireframe_lines(
    mesh: &redox_render::Mesh,
    model: redox_math::Mat4,
    color: [f32; 4],
) -> Vec<(Vec3, Vec3, [f32; 4])> {
    use redox_math::Vec3;
    let mut out = Vec::new();
    for tri in mesh.indices.chunks_exact(3) {
        let world = |i: u32| -> Vec3 {
            let v = &mesh.vertices[i as usize];
            let p = model * Vec3::new(v.position[0], v.position[1], v.position[2]).extend(1.0);
            p.truncate()
        };
        let a = world(tri[0]);
        let b = world(tri[1]);
        let c = world(tri[2]);
        out.push((a, b, color));
        out.push((b, c, color));
        out.push((c, a, color));
    }
    out
}

/// Wireframe unit cube (ghost / git old position).
pub fn ghost_cube_lines(center: Vec3, color: [f32; 4]) -> Vec<(Vec3, Vec3, [f32; 4])> {
    let h = 0.5;
    let c = [
        center + Vec3::new(-h, -h, -h),
        center + Vec3::new(h, -h, -h),
        center + Vec3::new(h, -h, h),
        center + Vec3::new(-h, -h, h),
        center + Vec3::new(-h, h, -h),
        center + Vec3::new(h, h, -h),
        center + Vec3::new(h, h, h),
        center + Vec3::new(-h, h, h),
    ];
    let edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    edges
        .into_iter()
        .map(|(a, b)| (c[a], c[b], color))
        .collect()
}

/// Vector from old → new for git diff.
pub fn ghost_move_line(old: Vec3, new: Vec3) -> (Vec3, Vec3, [f32; 4]) {
    (old, new, [1.0, 0.85, 0.2, 0.9])
}

/// Maps a window point inside the rectangle (`rect_min`, `rect_size`) to a pixel of the viewport
/// texture; `None` outside the rectangle (edges included).
///
/// Positions and sizes are in UI *points*; the texture is stretched to fill the rectangle. Do NOT
/// scale by pixels-per-point: that breaks picking under Windows DPI scaling.
pub fn window_to_viewport_coords(
    pos: [f32; 2],
    rect_min: [f32; 2],
    rect_size: [f32; 2],
    tex_size: (u32, u32),
) -> Option<(u32, u32)> {
    let inside = pos[0] >= rect_min[0]
        && pos[0] <= rect_min[0] + rect_size[0]
        && pos[1] >= rect_min[1]
        && pos[1] <= rect_min[1] + rect_size[1];
    if !inside {
        return None;
    }
    let rel = [pos[0] - rect_min[0], pos[1] - rect_min[1]];
    let w = rect_size[0].max(1e-3);
    let h = rect_size[1].max(1e-3);
    let uv_x = (rel[0] / w).clamp(0.0, 1.0);
    let uv_y = (rel[1] / h).clamp(0.0, 1.0);
    let x = (uv_x * tex_size.0 as f32).floor() as u32;
    let y = (uv_y * tex_size.1 as f32).floor() as u32;
    if x >= tex_size.0 || y >= tex_size.1 {
        None
    } else {
        Some((x.min(tex_size.0 - 1), y.min(tex_size.1 - 1)))
    }
}
