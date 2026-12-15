use redox_math::{Mat4, Quat, Vec3};
use redox_render::light::{DirectionalLight, LightScene};
use redox_render::material::Material;
use redox_render::mesh::primitive;
use redox_render::{RenderObject, Renderer};

use crate::sim::*;

// Presentation: particles (visual only, lives outside the deterministic Sim)
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub(crate) struct Particle {
    pub(crate) pos: Vec3,
    pub(crate) vel: Vec3,
    pub(crate) life: f32,
    pub(crate) max_life: f32,
    pub(crate) mat: usize,
    pub(crate) size: f32,
}

#[derive(Clone)]
pub(crate) struct Particles {
    pub(crate) items: Vec<Particle>,
    pub(crate) rng: u64,
}

impl Default for Particles {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            rng: 0x5EED_1234,
        }
    }
}

impl Particles {
    pub(crate) fn next01(&mut self) -> f32 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    pub(crate) fn burst(&mut self, at: Vec3, count: usize, mat: usize, speed: f32) {
        for _ in 0..count {
            let u = self.next01() * 2.0 - 1.0;
            let phi = self.next01() * std::f32::consts::TAU;
            let r = (1.0 - u * u).sqrt();
            let dir = Vec3::new(r * phi.cos(), u, r * phi.sin());
            let s = speed * (0.35 + 0.65 * self.next01());
            let mut vel = dir * s;
            vel.y += speed * 0.55;
            let life = 0.35 + 0.55 * self.next01();
            let size = 0.07 + 0.09 * self.next01();
            self.items.push(Particle {
                pos: at,
                vel,
                life,
                max_life: life,
                mat,
                size,
            });
        }
    }

    pub(crate) fn update(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        for p in &mut self.items {
            p.life -= dt;
            p.vel.y -= 6.5 * dt;
            p.pos += p.vel * dt;
            if p.pos.y < 0.06 {
                p.pos.y = 0.06;
                p.vel.y *= -0.35;
            }
        }
        self.items.retain(|p| p.life > 0.0);
    }
}

// ---------------------------------------------------------------------------
// Renderer setup: meshes, materials, lights (all advanced paths on)
// ---------------------------------------------------------------------------

pub(crate) struct Meshes {
    pub(crate) cube: usize,
    pub(crate) sphere: usize,
    pub(crate) coin: usize,
    /// Low-segment faceted sphere (fallback rocks/bushes/foliage).
    pub(crate) faceted: usize,
    pub(crate) trees: Vec<ObjAsset>,
    pub(crate) rocks: Vec<ObjAsset>,
    pub(crate) bushes: Vec<ObjAsset>,
    /// log, log stack, mushroom group, stump, grass tuft (by hash pick).
    pub(crate) extras: Vec<ObjAsset>,
}

/// A vendored low-poly model: normalized to height 1, origin at
/// bottom-centre. Empty `parts` when the asset file is unavailable.
pub(crate) struct ObjAsset {
    pub(crate) parts: Vec<(usize, usize)>, // (mesh_index, material_index)
}

pub(crate) fn asset_path(name: &str) -> Option<std::path::PathBuf> {
    let file = format!("{name}.obj");
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let candidates = [
        manifest.join("assets/lowpoly").join(&file),
        manifest.join("../rollout_game/assets/lowpoly").join(&file),
        std::path::PathBuf::from("assets/lowpoly").join(&file),
        std::path::PathBuf::from("crates/rollout_game/assets/lowpoly").join(&file),
    ];
    candidates.into_iter().find(|p| p.exists())
}

pub(crate) fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn parse_mtl(text: &str) -> std::collections::HashMap<String, Vec3> {
    let mut map = std::collections::HashMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("newmtl") => current = it.next().map(str::to_string),
            Some("Kd") => {
                let rgb: Vec<f32> = it.filter_map(|t| t.parse().ok()).collect();
                if rgb.len() == 3 {
                    if let Some(name) = &current {
                        map.insert(
                            name.clone(),
                            Vec3::new(
                                srgb_to_linear(rgb[0]),
                                srgb_to_linear(rgb[1]),
                                srgb_to_linear(rgb[2]),
                            ),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    map
}

pub(crate) fn resolve_idx(idx: i32, len: usize) -> i32 {
    if idx > 0 {
        idx - 1
    } else {
        len as i32 + idx
    }
}

pub(crate) fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn norm3(a: [f32; 3]) -> [f32; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l > 1e-12 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        [0.0, 1.0, 0.0]
    }
}

pub(crate) fn tangent_for(n: [f32; 3]) -> [f32; 3] {
    let a = if n[1].abs() < 0.99 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    norm3(cross3(n, a))
}

/// Minimal OBJ+MTL loader for the vendored Kenney CC0 low-poly set.
pub(crate) fn load_obj_asset(
    r: &mut Renderer,
    cache: &mut std::collections::HashMap<String, usize>,
    name: &str,
) -> ObjAsset {
    let empty = || ObjAsset { parts: Vec::new() };
    let Some(path) = asset_path(name) else {
        return empty();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return empty();
    };
    let mut colors: std::collections::HashMap<String, Vec3> = std::collections::HashMap::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("mtllib ") {
            let mtl_name = rest.split_whitespace().next().unwrap_or("");
            if let Ok(mtl_text) = std::fs::read_to_string(path.with_file_name(mtl_name)) {
                colors = parse_mtl(&mtl_text);
            }
            break;
        }
    }
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut groups: Vec<(String, Vec<[(i32, i32, i32); 3]>)> = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(kind) = it.next() else {
            continue;
        };
        match kind {
            "v" => {
                let c: Vec<f32> = it.filter_map(|t| t.parse().ok()).collect();
                if c.len() >= 3 {
                    positions.push([c[0], c[1], c[2]]);
                }
            }
            "vt" => {
                let c: Vec<f32> = it.filter_map(|t| t.parse().ok()).collect();
                uvs.push([
                    c.first().copied().unwrap_or(0.0),
                    c.get(1).copied().unwrap_or(0.0),
                ]);
            }
            "vn" => {
                let c: Vec<f32> = it.filter_map(|t| t.parse().ok()).collect();
                if c.len() >= 3 {
                    normals.push(norm3([c[0], c[1], c[2]]));
                }
            }
            "usemtl" => groups.push((it.next().unwrap_or("").to_string(), Vec::new())),
            "f" => {
                if groups.is_empty() {
                    groups.push((String::new(), Vec::new()));
                }
                let corners: Vec<(i32, i32, i32)> = it
                    .map(|tok| {
                        let mut p = tok.split('/');
                        let v = p.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
                        let vt = p.next().and_then(|s| s.parse::<i32>().ok());
                        let vn = p.next().and_then(|s| s.parse::<i32>().ok());
                        (
                            resolve_idx(v, positions.len()),
                            vt.map(|x| resolve_idx(x, uvs.len())).unwrap_or(-1),
                            vn.map(|x| resolve_idx(x, normals.len())).unwrap_or(-1),
                        )
                    })
                    .collect();
                if corners.len() >= 3 {
                    let g = groups.last_mut().unwrap();
                    for w in 1..corners.len() - 1 {
                        g.1.push([corners[0], corners[w], corners[w + 1]]);
                    }
                }
            }
            _ => {}
        }
    }
    if positions.is_empty() {
        return empty();
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in &positions {
        for i in 0..3 {
            min[i] = min[i].min(p[i]);
            max[i] = max[i].max(p[i]);
        }
    }
    let height = (max[1] - min[1]).max(1e-6);
    let scale = 1.0 / height;
    let cx = (min[0] + max[0]) * 0.5;
    let cz = (min[2] + max[2]) * 0.5;
    let norm_pos = |p: [f32; 3]| -> [f32; 3] {
        [
            (p[0] - cx) * scale,
            (p[1] - min[1]) * scale,
            (p[2] - cz) * scale,
        ]
    };
    let mut parts = Vec::new();
    for (mat_name, faces) in &groups {
        if faces.is_empty() {
            continue;
        }
        let mut verts: Vec<redox_render::mesh::Vertex> = Vec::new();
        let mut idxs: Vec<u32> = Vec::new();
        let mut dedup: std::collections::HashMap<(i32, i32, i32), u32> =
            std::collections::HashMap::new();
        for (fi, tri) in faces.iter().enumerate() {
            let pa = positions[tri[0].0.max(0) as usize];
            let pb = positions[tri[1].0.max(0) as usize];
            let pc = positions[tri[2].0.max(0) as usize];
            let u = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
            let v = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
            let fnorm = norm3(cross3(u, v));
            for (j, corner) in tri.iter().enumerate() {
                let (vi, ti, ni) = *corner;
                let key = if ni >= 0 {
                    (vi, ti, ni)
                } else {
                    (vi, ti, -1 - (fi as i32) * 3 - j as i32)
                };
                if let Some(&existing) = dedup.get(&key) {
                    idxs.push(existing);
                    continue;
                }
                let n = if ni >= 0 {
                    normals[ni as usize]
                } else {
                    fnorm
                };
                let id = verts.len() as u32;
                verts.push(redox_render::mesh::Vertex {
                    position: norm_pos(positions[vi.max(0) as usize]),
                    normal: n,
                    uv: if ti >= 0 { uvs[ti as usize] } else { [0.0, 0.0] },
                    uv2: [0.0, 0.0],
                    tangent: tangent_for(n),
                });
                dedup.insert(key, id);
                idxs.push(id);
            }
        }
        if verts.is_empty() {
            continue;
        }
        let mesh_idx = r.upload_mesh(&redox_render::mesh::Mesh::new(verts, idxs));
        let mat_idx = if let Some(&m) = cache.get(mat_name) {
            m
        } else {
            let color = colors
                .get(mat_name)
                .copied()
                .unwrap_or(Vec3::new(0.6, 0.6, 0.6));
            let m = r.add_material(Material::solid(color));
            cache.insert(mat_name.clone(), m);
            m
        };
        parts.push((mesh_idx, mat_idx));
    }
    ObjAsset { parts }
}

/// Flat-shaded low-segment sphere: per-face vertices and normals.
pub(crate) fn faceted_sphere(radius: f32, segments: u32) -> redox_render::mesh::Mesh {
    let src = primitive::create_sphere(radius, segments);
    let mut verts = Vec::with_capacity(src.indices.len());
    let mut idxs = Vec::with_capacity(src.indices.len());
    for tri in src.indices.chunks_exact(3) {
        let p = |i: u32| src.vertices[i as usize].position;
        let (a, b, c) = (p(tri[0]), p(tri[1]), p(tri[2]));
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = norm3(cross3(u, v));
        for &i in tri {
            let mut vert = src.vertices[i as usize];
            vert.normal = n;
            idxs.push(verts.len() as u32);
            verts.push(vert);
        }
    }
    redox_render::mesh::Mesh::new(verts, idxs)
}

pub(crate) struct Mats {
    pub(crate) track: usize,
    pub(crate) grass: usize,
    pub(crate) curb_red: usize,
    pub(crate) curb_white: usize,
    pub(crate) lane: usize,
    pub(crate) ball_skins: [usize; 4],
    pub(crate) low: usize,
    pub(crate) low_cap: usize,
    pub(crate) tall: usize,
    pub(crate) tall_cap: usize,
    pub(crate) coin: usize,
    pub(crate) trunk: usize,
    pub(crate) foliage: usize,
    pub(crate) bush: usize,
    pub(crate) rock: usize,
    pub(crate) spark: usize,
    pub(crate) ember: usize,
    pub(crate) boost: usize,
    pub(crate) magnet: usize,
}

pub(crate) fn make_meshes(r: &mut Renderer) -> Meshes {
    let mut mat_cache: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let trees = ["tree_default", "tree_cone", "tree_detailed", "tree_blocks"]
        .iter()
        .map(|n| load_obj_asset(r, &mut mat_cache, n))
        .collect();
    let rocks = ["rock_largeA", "rock_largeD", "rock_smallB", "rock_smallE"]
        .iter()
        .map(|n| load_obj_asset(r, &mut mat_cache, n))
        .collect();
    let bushes = ["plant_bush", "plant_bushLarge", "plant_bushDetailed"]
        .iter()
        .map(|n| load_obj_asset(r, &mut mat_cache, n))
        .collect();
    let extras = [
        "log",
        "log_stack",
        "mushroom_redGroup",
        "stump_roundDetailed",
        "grass_large",
    ]
    .iter()
    .map(|n| load_obj_asset(r, &mut mat_cache, n))
    .collect();
    Meshes {
        cube: r.upload_mesh(&primitive::create_cube()),
        sphere: r.upload_mesh(&primitive::create_sphere(0.5, 24)),
        coin: r.upload_mesh(&primitive::create_torus(0.30, 0.10, 20, 10)),
        faceted: r.upload_mesh(&faceted_sphere(0.5, 10)),
        trees,
        rocks,
        bushes,
        extras,
    }
}

pub(crate) fn emissive(r: &mut Renderer, base: Vec3, glow: Vec3) -> usize {
    let mut m = Material::solid(base);
    m.emissive = glow;
    r.add_material(m)
}

pub(crate) fn make_materials(r: &mut Renderer) -> Mats {
    Mats {
        track: r.add_material(Material::solid(Vec3::new(0.16, 0.17, 0.22))),
        grass: r.add_material(Material::solid(Vec3::new(0.17, 0.37, 0.15))),
        curb_red: r.add_material(Material::solid(Vec3::new(0.72, 0.15, 0.11))),
        curb_white: r.add_material(Material::solid(Vec3::new(0.84, 0.84, 0.80))),
        lane: emissive(r, Vec3::new(0.88, 0.88, 0.82), Vec3::new(0.16, 0.16, 0.14)),
        ball_skins: [
            emissive(r, Vec3::new(0.95, 0.34, 0.14), Vec3::new(0.22, 0.05, 0.015)),
            emissive(r, Vec3::new(0.20, 0.50, 1.00), Vec3::new(0.04, 0.10, 0.30)),
            emissive(r, Vec3::new(0.45, 0.95, 0.25), Vec3::new(0.08, 0.25, 0.04)),
            emissive(r, Vec3::new(0.75, 0.35, 1.00), Vec3::new(0.25, 0.07, 0.35)),
        ],
        low: r.add_material(Material::solid(Vec3::new(0.94, 0.54, 0.12))),
        low_cap: emissive(r, Vec3::new(0.98, 0.74, 0.30), Vec3::new(0.10, 0.06, 0.01)),
        tall: r.add_material(Material::solid(Vec3::new(0.70, 0.13, 0.17))),
        tall_cap: emissive(r, Vec3::new(0.90, 0.30, 0.29), Vec3::new(0.08, 0.02, 0.02)),
        coin: emissive(r, Vec3::new(1.0, 0.75, 0.20), Vec3::new(1.6, 1.1, 0.25)),
        trunk: r.add_material(Material::solid(Vec3::new(0.34, 0.21, 0.11))),
        foliage: r.add_material(Material::solid(Vec3::new(0.15, 0.44, 0.17))),
        bush: r.add_material(Material::solid(Vec3::new(0.11, 0.33, 0.13))),
        rock: r.add_material(Material::solid(Vec3::new(0.42, 0.44, 0.48))),
        spark: emissive(r, Vec3::new(1.0, 0.85, 0.30), Vec3::new(3.0, 2.2, 0.6)),
        ember: emissive(r, Vec3::new(1.0, 0.40, 0.10), Vec3::new(2.5, 0.7, 0.15)),
        boost: emissive(r, Vec3::new(0.25, 0.85, 1.0), Vec3::new(0.4, 1.6, 2.2)),
        magnet: emissive(r, Vec3::new(0.25, 0.95, 0.65), Vec3::new(0.3, 1.8, 0.9)),
    }
}

pub(crate) fn configure_renderer(r: &mut Renderer) {
    r.set_aa_sharp(true);
    r.set_ssao_enabled(true);
    r.bloom_enabled = true;
    r.set_exposure(0.9);
    r.set_ibl_intensity(0.55);
    load_environment(r);
}

/// HDR sky + image-based lighting from `assets/skybox.hdr` (skipped when missing).
pub(crate) fn load_environment(r: &mut Renderer) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/skybox.hdr");
    let Ok(bytes) = std::fs::read(&path) else {
        log::warn!(
            "no environment at {}; using the flat clear colour",
            path.display()
        );
        return;
    };
    match redox_render::resource::texture::Texture::from_hdr_bytes(
        &r.device, &r.queue, &bytes, "skybox",
    ) {
        Ok(texture) => {
            r.set_environment(&texture);
            r.set_skybox(true);
        }
        Err(e) => log::warn!("failed to decode {}: {e}", path.display()),
    }
}

pub(crate) fn light_scene() -> LightScene {
    let mut sun =
        DirectionalLight::new(Vec3::new(-0.45, 1.0, 0.55), Vec3::new(1.0, 0.94, 0.84), 2.2);
    sun.soft_shadows = false;
    sun.vsm = true;
    LightScene {
        directional: sun,
        ambient: Vec3::new(0.12, 0.14, 0.17),
        points: vec![],
        spots: vec![],
    }
}

// ---------------------------------------------------------------------------
// Scene assembly (rebuilt every frame from Sim + particles)
// ---------------------------------------------------------------------------

pub(crate) fn flat_object(r: &Renderer, model: Mat4, mesh: usize, material: usize) -> RenderObject {
    let bounds = r.get_mesh_bounds(mesh).map_or(
        redox_math::Aabb {
            min: Vec3::splat(-1.0e9),
            max: Vec3::splat(1.0e9),
        },
        |b| b.transform(model),
    );
    RenderObject {
        id: 0,
        shadow_class: redox_render::shadow::ShadowClass::Auto,
        deforms: false,
        pose_version: 0,
        model_matrix: model,
        color: [1.0; 4],
        mesh_index: mesh,
        material_index: material,
        bounds,
    }
}

pub(crate) fn box_at(
    r: &Renderer,
    out: &mut Vec<RenderObject>,
    scale: Vec3,
    rot: Quat,
    pos: Vec3,
    mesh: usize,
    mat: usize,
) {
    out.push(flat_object(
        r,
        Mat4::from_scale_rotation_translation(scale, rot, pos),
        mesh,
        mat,
    ));
}

pub(crate) fn scene_objects(
    r: &Renderer,
    sim: &Sim,
    particles: &Particles,
    meshes: &Meshes,
    mats: &Mats,
    time: f32,
    ball_skin: usize,
) -> Vec<RenderObject> {
    let mut out = Vec::with_capacity(288);
    let pz = sim.pos.z;
    let current = sim.chunk_index_at(pz);

    // Chunk-sized grass/track/lane segments (small triangles keep the VG
    // cluster cull cheap; a single 240 m slab spans every cluster).
    for index in (current - 1)..=(current + 4) {
        let cz = -(index as f32 * CHUNK_LEN + CHUNK_LEN * 0.5);
        box_at(
            r,
            &mut out,
            Vec3::new(90.0, 0.5, CHUNK_LEN),
            Quat::IDENTITY,
            Vec3::new(0.0, -0.27, cz),
            meshes.cube,
            mats.grass,
        );
        box_at(
            r,
            &mut out,
            Vec3::new(7.6, 0.12, CHUNK_LEN),
            Quat::IDENTITY,
            Vec3::new(0.0, -0.06, cz),
            meshes.cube,
            mats.track,
        );
        for lx in [-1.2f32, 1.2] {
            box_at(
                r,
                &mut out,
                Vec3::new(0.12, 0.024, CHUNK_LEN),
                Quat::IDENTITY,
                Vec3::new(lx, 0.012, cz),
                meshes.cube,
                mats.lane,
            );
        }
    }

    // Alternating red/white kerbs along both track edges.
    for index in (current - 1)..=(current + 4) {
        let cz = -(index as f32 * CHUNK_LEN + CHUNK_LEN * 0.5);
        for (side, mat) in [
            (-1.0f32, if index % 2 == 0 { mats.curb_red } else { mats.curb_white }),
            (1.0f32, if index % 2 == 0 { mats.curb_white } else { mats.curb_red }),
        ] {
            box_at(
                r,
                &mut out,
                Vec3::new(0.5, 0.12, CHUNK_LEN),
                Quat::IDENTITY,
                Vec3::new(side * 4.05, 0.06, cz),
                meshes.cube,
                mat,
            );
        }
    }

    for index in (current - 1)..=(current + 3) {
        let Some(chunk) = sim.chunks.get(&index) else {
            continue;
        };
        for obstacle in &chunk.obstacles {
            let oz = -(index as f32 * CHUNK_LEN + obstacle.dz);
            let w = obstacle.lanes as f32 * 2.4;
            let (base_mat, cap_mat, base_h, depth) = if obstacle.top <= 1.2 {
                (mats.low, mats.low_cap, obstacle.top - 0.16, 0.5)
            } else {
                (mats.tall, mats.tall_cap, obstacle.top - 0.22, 0.62)
            };
            let cx = obstacle.eff_center_x(time);
            box_at(
                r,
                &mut out,
                Vec3::new(w, base_h, depth),
                Quat::IDENTITY,
                Vec3::new(cx, base_h * 0.5, oz),
                meshes.cube,
                base_mat,
            );
            box_at(
                r,
                &mut out,
                Vec3::new(w, obstacle.top - base_h, depth + 0.07),
                Quat::IDENTITY,
                Vec3::new(cx, base_h + (obstacle.top - base_h) * 0.5, oz),
                meshes.cube,
                cap_mat,
            );
        }
        for pad in &chunk.pads {
            if pad.taken {
                continue;
            }
            let pz = -(index as f32 * CHUNK_LEN + pad.dz);
            box_at(
                r,
                &mut out,
                Vec3::new(2.0, 0.05, 1.7),
                Quat::IDENTITY,
                Vec3::new(LANES[pad.lane as usize], 0.03, pz),
                meshes.cube,
                mats.boost,
            );
        }
        for pickup in &chunk.magnets {
            if pickup.taken {
                continue;
            }
            let pz = -(index as f32 * CHUNK_LEN + pickup.dz);
            let spin = Quat::from_rotation_y(time * 2.2 + pickup.dz);
            box_at(
                r,
                &mut out,
                Vec3::splat(1.5),
                spin,
                Vec3::new(LANES[pickup.lane as usize], 0.95, pz),
                meshes.coin,
                mats.magnet,
            );
        }
        for coin in &chunk.coins {
            if coin.taken {
                continue;
            }
            let cz = -(index as f32 * CHUNK_LEN + coin.dz);
            let spin = Quat::from_rotation_y(time * 2.6 + coin.dz * 1.7)
                * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
            let bob = 0.08 * (time * 3.0 + coin.dz).sin();
            box_at(
                r,
                &mut out,
                Vec3::ONE,
                spin,
                Vec3::new(LANES[coin.lane as usize], coin.dy + bob, cz),
                meshes.coin,
                mats.coin,
            );
        }
        for decor in &chunk.decor {
            let cz = -(index as f32 * CHUNK_LEN + decor.dz);
            let rot = Quat::from_rotation_y(decor.rot);
            let s = decor.scale;
            let h = ((decor.dz * 131.0) as u32)
                .wrapping_add((index as u32).wrapping_mul(2654435761));
            let pick = |n: usize| if n == 0 { 0 } else { (h as usize) % n };
            let emit = |out: &mut Vec<RenderObject>, asset: &ObjAsset, scale: Vec3| {
                for &(m, mt) in &asset.parts {
                    box_at(
                        r,
                        out,
                        scale,
                        rot,
                        Vec3::new(decor.x, 0.0, cz),
                        m,
                        mt,
                    );
                }
            };
            match decor.kind {
                DecorKind::Tree => {
                    let asset = &meshes.trees[pick(meshes.trees.len())];
                    if asset.parts.is_empty() {
                        box_at(
                            r,
                            &mut out,
                            Vec3::new(0.22 * s, 1.3 * s, 0.22 * s),
                            rot,
                            Vec3::new(decor.x, 0.65 * s, cz),
                            meshes.cube,
                            mats.trunk,
                        );
                        box_at(
                            r,
                            &mut out,
                            Vec3::new(1.7 * s, 1.35 * s, 1.7 * s),
                            rot,
                            Vec3::new(decor.x, 1.8 * s, cz),
                            meshes.faceted,
                            mats.foliage,
                        );
                    } else {
                        emit(&mut out, asset, Vec3::splat(2.4 * s));
                    }
                }
                DecorKind::Rock => {
                    let asset = &meshes.rocks[pick(meshes.rocks.len())];
                    if asset.parts.is_empty() {
                        box_at(
                            r,
                            &mut out,
                            Vec3::new(1.15 * s, 0.65 * s, 0.9 * s),
                            rot,
                            Vec3::new(decor.x, 0.28 * s, cz),
                            meshes.faceted,
                            mats.rock,
                        );
                    } else {
                        let hh = 0.55 * s;
                        emit(&mut out, asset, Vec3::new(hh * 1.3, hh * 0.85, hh * 1.05));
                    }
                }
                DecorKind::Bush => {
                    // Occasional accent props among the bushes.
                    let extra_idx = match h % 16 {
                        0 => Some(2), // mushroom group
                        1 => Some(0), // log
                        2 => Some(3), // stump
                        3 => Some(4), // grass tuft
                        _ => None,
                    };
                    let mut done = false;
                    if let Some(ei) = extra_idx {
                        let asset = &meshes.extras[ei];
                        if !asset.parts.is_empty() {
                            let hh = match ei {
                                2 => 0.5 * s,
                                0 => 0.45 * s,
                                3 => 0.7 * s,
                                _ => 0.55 * s,
                            };
                            emit(&mut out, asset, Vec3::splat(hh));
                            done = true;
                        }
                    }
                    if !done {
                        let asset = &meshes.bushes[pick(meshes.bushes.len())];
                        if asset.parts.is_empty() {
                            box_at(
                                r,
                                &mut out,
                                Vec3::new(1.3 * s, 0.75 * s, 1.3 * s),
                                rot,
                                Vec3::new(decor.x, 0.32 * s, cz),
                                meshes.faceted,
                                mats.bush,
                            );
                        } else {
                            emit(&mut out, asset, Vec3::splat(0.85 * s));
                        }
                    }
                }
            }
        }
    }

    // The ball, rolling about +X (travel is toward -Z).
    let roll = Quat::from_axis_angle(Vec3::X, -sim.roll_angle);
    box_at(
        r,
        &mut out,
        Vec3::ONE,
        roll,
        sim.pos,
        meshes.sphere,
        mats.ball_skins[ball_skin.min(3)],
    );

    for p in &particles.items {
        let s = p.size * (p.life / p.max_life).clamp(0.15, 1.0) * 2.0;
        box_at(
            r,
            &mut out,
            Vec3::splat(s),
            Quat::IDENTITY,
            p.pos,
            meshes.cube,
            p.mat,
        );
    }

    out
}

// ---------------------------------------------------------------------------
