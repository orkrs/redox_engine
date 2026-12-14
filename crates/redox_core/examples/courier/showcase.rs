//! Graphics of the courier demo that go beyond the basic forward frame: contact-hardening
//! shadows, screen-space reflections, height fog with sun scatter, global illumination from the
//! level's boxes and a light motion blur.

use redox_math::Vec3;
use redox_render::GiQuality;
use redox_render::Renderer;
use redox_render::mesh::primitive;
use redox_render::post::fog::FogSettings;
use redox_render::post::post_fx::MotionBlurSettings;
use redox_render::post::ssr::SsrSettings;
use redox_render::sdf::SdfBrick;
use redox_render::sdf::bake_mesh;
use redox_render::sdf::global::SdfBox;
use redox_render::shadow::smrt::SmrtQuality;

use crate::game::Level;

/// Thickness of the ground slab the GI volume sees.
const GROUND_THICKNESS: f32 = 0.25;

/// Switches the new rendering features on. `gi` builds the GI volume from the arena and crates
/// unless `sdf_dir` already contains streamed `.sdf` cells (GI-07).
pub fn apply(r: &mut Renderer, level: &Level, gi: bool, sdf_dir: Option<&std::path::Path>) {
    r.set_smrt_quality(SmrtQuality::Quality);
    if std::env::var_os("REDOX_NO_SSR").is_none() {
        r.set_ssr(Some(SsrSettings {
            max_roughness: 0.45,
            intensity: 0.7,
            ..Default::default()
        }));
    }
    r.set_fog(Some(FogSettings {
        color: [0.62, 0.72, 0.85],
        density: 0.012,
        height_falloff: 0.2,
        sun_scatter: 0.6,
        ..Default::default()
    }));
    r.set_fog_froxel(true);
    r.set_motion_blur(Some(MotionBlurSettings {
        shutter: 0.35,
        max_pixels: 14.0,
        taps: 8,
        spread_beyond_edges: false,
    }));
    if gi {
        r.set_gi_quality(GiQuality::Medium);
        let streamed = sdf_dir.is_some_and(|dir| {
            redox_core::gi_streaming::gi_sdf_resource_if_present(dir, level.half * 4.0).is_some()
        });
        if !streamed {
            r.set_gi_static_geometry(&level_boxes(level));
        }
        r.set_gi_enabled(true);
    }
    bake_shadow_sdf(r, level);
}

/// Bakes the level's static boxes (ground slab + crates) into the renderer's SDF
/// shadow atlas. VG surfaces are absent from the classic prepass, so the screen-space
/// VSM trace holds no shadow for them; the SDF cone trace in the VG resolve shades
/// them instead. One brick over the whole arena (coarse but stable).
fn bake_shadow_sdf(r: &mut Renderer, level: &Level) {
    let template = primitive::create_cube();
    let mut mesh = primitive::create_cube();
    mesh.vertices.clear();
    mesh.indices.clear();
    let half = level.half;
    let mut push_box = |center: Vec3, size: Vec3, mesh: &mut redox_render::mesh::Mesh| {
        let base = mesh.vertices.len() as u32;
        for v in &template.vertices {
            let mut nv = *v;
            nv.position = [
                center.x + v.position[0] * size.x,
                center.y + v.position[1] * size.y,
                center.z + v.position[2] * size.z,
            ];
            mesh.vertices.push(nv);
        }
        mesh.indices
            .extend(template.indices.iter().map(|i| base + i));
    };
    push_box(
        Vec3::new(0.0, -0.125, 0.0),
        Vec3::new(half * 2.0, 0.25, half * 2.0),
        &mut mesh,
    );
    for c in &level.crates {
        push_box(
            Vec3::new(c.x, c.half, c.z),
            Vec3::splat(c.half * 2.0),
            &mut mesh,
        );
    }
    let (mut min, mut max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for v in &mesh.vertices {
        let p = Vec3::new(v.position[0], v.position[1], v.position[2]);
        min = min.min(p);
        max = max.max(p);
    }
    // bake_mesh centres its domain on mesh.aabb — the template cube's stale
    // unit AABB must be replaced or the field is baked ~0.9 m off-center.
    mesh.aabb = redox_math::Aabb { min, max };
    let world_size = (max - min) + Vec3::splat(2.0);
    let origin_ws = (min + max) * 0.5;
    let brick = SdfBrick {
        field: bake_mesh(&mesh, world_size),
        origin_ws,
        world_size,
    };
    r.sdf_gpu.upload_bricks(&r.queue, std::slice::from_ref(&brick));
}

/// The arena slab and every crate as axis-aligned boxes with their albedo.
fn level_boxes(level: &Level) -> Vec<SdfBox> {
    let half = level.half;
    let mut boxes = vec![SdfBox {
        min: Vec3::new(-half, -GROUND_THICKNESS, -half),
        max: Vec3::new(half, 0.0, half),
        albedo: Vec3::new(0.30, 0.42, 0.28),
        emissive: Vec3::ZERO,
    }];
    boxes.extend(level.crates.iter().map(|c| SdfBox {
        min: Vec3::new(c.x - c.half, 0.0, c.z - c.half),
        max: Vec3::new(c.x + c.half, c.half * 2.0, c.z + c.half),
        albedo: Vec3::new(0.55, 0.38, 0.22),
        emissive: Vec3::ZERO,
    }));
    boxes
}
