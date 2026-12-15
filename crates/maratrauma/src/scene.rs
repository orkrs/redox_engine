//! Scene assembly: submarine interior/exterior built from primitives and
//! faceted low-poly shapes, crew bodies, creatures, water/fire/breach FX.

use redox_math::{Mat4, Quat, Vec3};
use redox_render::light::{DirectionalLight, LightScene, PointLight};
use redox_render::material::Material;
use redox_render::mesh::primitive;
use redox_render::{RenderObject, Renderer};

use crate::sim::*;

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
    rng: u64,
}

impl Default for Particles {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            rng: 0x5EED_777,
        }
    }
}

impl Particles {
    fn next01(&mut self) -> f32 {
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
            vel.y += speed * 0.4;
            let life = 0.3 + 0.5 * self.next01();
            let size = 0.05 + 0.08 * self.next01();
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
            p.vel.y -= 5.0 * dt;
            p.pos += p.vel * dt;
        }
        self.items.retain(|p| p.life > 0.0);
    }
}

pub(crate) struct Meshes {
    pub(crate) cube: usize,
    pub(crate) sphere: usize,
    pub(crate) faceted: usize,
}

pub(crate) struct Mats {
    pub(crate) hull: usize,
    pub(crate) hull_dark: usize,
    pub(crate) floor: usize,
    pub(crate) wall: usize,
    pub(crate) accents: [usize; 6],
    pub(crate) water: usize,
    pub(crate) fire: usize,
    pub(crate) reactor_glow: usize,
    pub(crate) screen_cyan: usize,
    pub(crate) screen_green: usize,
    pub(crate) screen_amber: usize,
    pub(crate) light_strip: usize,
    pub(crate) porthole: usize,
    pub(crate) hole: usize,
    pub(crate) rock: usize,
    pub(crate) seabed: usize,
    pub(crate) kelp: usize,
    pub(crate) mineral: usize,
    pub(crate) flesh: usize,
    pub(crate) flesh_dark: usize,
    pub(crate) raptor: usize,
    pub(crate) suits: [usize; 5],
    pub(crate) helmet: usize,
    pub(crate) skin: usize,
    pub(crate) weapon: usize,
    pub(crate) muzzle: usize,
    pub(crate) crate_mat: usize,
}

fn emissive(r: &mut Renderer, base: Vec3, glow: Vec3) -> usize {
    let mut m = Material::solid(base);
    m.emissive = glow;
    r.add_material(m)
}

pub(crate) fn make_meshes(r: &mut Renderer) -> Meshes {
    Meshes {
        cube: r.upload_mesh(&primitive::create_cube()),
        sphere: r.upload_mesh(&primitive::create_sphere(0.5, 20)),
        faceted: r.upload_mesh(&faceted_sphere(0.5, 10)),
    }
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm3(a: [f32; 3]) -> [f32; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l > 1e-12 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn faceted_sphere(radius: f32, segments: u32) -> redox_render::mesh::Mesh {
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

pub(crate) fn make_materials(r: &mut Renderer) -> Mats {
    let accent_colors = [
        Vec3::new(0.85, 0.40, 0.12),
        Vec3::new(0.85, 0.65, 0.15),
        Vec3::new(0.35, 0.60, 0.85),
        Vec3::new(0.30, 0.85, 0.55),
        Vec3::new(0.25, 0.75, 0.80),
        Vec3::new(0.75, 0.35, 0.65),
    ];
    let mut accents = [0usize; 6];
    for (i, c) in accent_colors.iter().enumerate() {
        accents[i] = r.add_material(Material::solid(*c));
    }
    let mut suits = [0usize; 5];
    for (i, role) in [
        Role::Captain,
        Role::Engineer,
        Role::Mechanic,
        Role::Medic,
        Role::Security,
    ]
    .iter()
    .enumerate()
    {
        suits[i] = r.add_material(Material::solid(role.suit_color()));
    }
    Mats {
        hull: r.add_material(Material::solid(Vec3::new(0.24, 0.30, 0.37))),
        hull_dark: r.add_material(Material::solid(Vec3::new(0.13, 0.16, 0.20))),
        floor: r.add_material(Material::solid(Vec3::new(0.17, 0.20, 0.23))),
        wall: r.add_material(Material::solid(Vec3::new(0.32, 0.40, 0.44))),
        accents,
        water: emissive(r, Vec3::new(0.05, 0.22, 0.42), Vec3::new(0.0, 0.04, 0.09)),
        fire: emissive(r, Vec3::new(1.0, 0.45, 0.08), Vec3::new(3.2, 1.3, 0.25)),
        reactor_glow: emissive(r, Vec3::new(1.0, 0.55, 0.15), Vec3::new(2.8, 1.3, 0.3)),
        screen_cyan: emissive(r, Vec3::new(0.10, 0.55, 0.65), Vec3::new(0.15, 1.3, 1.5)),
        screen_green: emissive(r, Vec3::new(0.15, 0.65, 0.30), Vec3::new(0.2, 1.4, 0.5)),
        screen_amber: emissive(r, Vec3::new(0.70, 0.45, 0.10), Vec3::new(1.5, 0.9, 0.2)),
        light_strip: emissive(r, Vec3::new(0.80, 0.88, 0.85), Vec3::new(0.9, 1.1, 1.0)),
        porthole: emissive(r, Vec3::new(0.04, 0.16, 0.30), Vec3::new(0.03, 0.14, 0.28)),
        hole: r.add_material(Material::solid(Vec3::new(0.02, 0.04, 0.08))),
        rock: r.add_material(Material::solid(Vec3::new(0.34, 0.32, 0.29))),
        seabed: r.add_material(Material::solid(Vec3::new(0.23, 0.26, 0.20))),
        kelp: r.add_material(Material::solid(Vec3::new(0.10, 0.38, 0.18))),
        mineral: emissive(r, Vec3::new(0.20, 0.85, 0.75), Vec3::new(0.3, 2.0, 1.7)),
        flesh: r.add_material(Material::solid(Vec3::new(0.55, 0.20, 0.25))),
        flesh_dark: r.add_material(Material::solid(Vec3::new(0.38, 0.16, 0.34))),
        raptor: r.add_material(Material::solid(Vec3::new(0.16, 0.34, 0.38))),
        suits,
        helmet: r.add_material(Material::solid(Vec3::new(0.85, 0.85, 0.82))),
        skin: r.add_material(Material::solid(Vec3::new(0.82, 0.62, 0.48))),
        weapon: r.add_material(Material::solid(Vec3::new(0.18, 0.20, 0.24))),
        muzzle: emissive(r, Vec3::new(1.0, 0.80, 0.30), Vec3::new(4.0, 3.0, 1.0)),
        crate_mat: r.add_material(Material::solid(Vec3::new(0.45, 0.32, 0.18))),
    }
}

pub(crate) fn configure_renderer(r: &mut Renderer) {
    r.set_aa_sharp(true);
    r.set_ssao_enabled(true);
    r.bloom_enabled = true;
    r.set_exposure(0.9);
    r.set_ibl_intensity(0.5);
    load_environment(r);
}

fn load_environment(r: &mut Renderer) {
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

pub(crate) fn make_lights(sim: &Sim, eye: Vec3) -> LightScene {
    let mut sun = DirectionalLight::new(
        Vec3::new(-0.3, 0.8, 0.4),
        Vec3::new(0.55, 0.75, 0.80),
        1.1,
    );
    sun.soft_shadows = false;
    sun.vsm = true;
    let mut points = vec![PointLight::new(
        eye + Vec3::new(0.0, 0.4, 0.0),
        Vec3::new(1.0, 0.90, 0.75),
        30.0,
        18.0,
    )];
    points[0].cast_shadows = false;
    if sim.rod_charge > 0.0 {
        let mut reactor_light = PointLight::new(
            Vec3::new(-15.0, 1.8, -1.5),
            Vec3::new(1.0, 0.55, 0.20),
            22.0,
            12.0,
        );
        reactor_light.cast_shadows = false;
        points.push(reactor_light);
    }
    LightScene {
        directional: sun,
        ambient: Vec3::new(0.10, 0.13, 0.15),
        points,
        spots: vec![],
    }
}

fn flat_object(r: &Renderer, model: Mat4, mesh: usize, material: usize) -> RenderObject {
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

fn bx(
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

/// Rotate a local offset by yaw (forward convention: (cos, 0, sin)).
fn rot_y(v: Vec3, yaw: f32) -> Vec3 {
    let (s, c) = yaw.sin_cos();
    Vec3::new(v.x * c - v.z * s, v.y, v.x * s + v.z * c)
}

fn q_yaw(yaw: f32) -> Quat {
    Quat::from_rotation_y(-yaw)
}

pub(crate) fn scene_objects(
    r: &Renderer,
    sim: &Sim,
    particles: &Particles,
    meshes: &Meshes,
    mats: &Mats,
    hide_player: bool,
    view: Option<(f32, f32)>,
) -> Vec<RenderObject> {
    let mut out = Vec::with_capacity(640);
    let t = sim.time;

    // ---- Exterior hull shell (seen during EVA) ----
    bx(r, &mut out, Vec3::new(38.0, 0.4, 8.6), Quat::IDENTITY, Vec3::new(0.0, 3.35, 0.0), meshes.cube, mats.hull);
    bx(r, &mut out, Vec3::new(38.0, 0.5, 8.6), Quat::IDENTITY, Vec3::new(0.0, -0.45, 0.0), meshes.cube, mats.hull_dark);
    for side in [-1.0f32, 1.0] {
        bx(r, &mut out, Vec3::new(38.0, 4.0, 0.35), Quat::IDENTITY, Vec3::new(0.0, 1.5, side * 4.1), meshes.cube, mats.hull);
    }
    bx(r, &mut out, Vec3::new(0.6, 4.4, 8.6), Quat::IDENTITY, Vec3::new(18.8, 1.5, 0.0), meshes.cube, mats.hull);
    // Turret dome + barrel on the roof near the airlock.
    bx(r, &mut out, Vec3::new(2.2, 1.1, 2.2), Quat::IDENTITY, Vec3::new(15.0, 3.9, 0.0), meshes.faceted, mats.hull_dark);
    let turret_yaw = turret_yaw(sim);
    let barrel_dir = Vec3::new(turret_yaw.cos(), 0.25, turret_yaw.sin());
    bx(
        r,
        &mut out,
        Vec3::new(2.6, 0.28, 0.28),
        q_yaw(turret_yaw),
        Vec3::new(15.0, 4.1, 0.0) + barrel_dir * 1.2,
        meshes.cube,
        mats.hull_dark,
    );

    // ---- Interior per compartment ----
    for comp in 0..COMP_COUNT {
        let x0 = COMP_BOUNDS[comp];
        let x1 = COMP_BOUNDS[comp + 1];
        let w = x1 - x0;
        let cc = (x0 + x1) * 0.5;
        bx(r, &mut out, Vec3::new(w, 0.2, 7.6), Quat::IDENTITY, Vec3::new(cc, -0.1, 0.0), meshes.cube, mats.floor);
        bx(r, &mut out, Vec3::new(w, 0.2, 7.6), Quat::IDENTITY, Vec3::new(cc, 3.1, 0.0), meshes.cube, mats.hull_dark);
        // accent floor stripes
        for side in [-1.0f32, 1.0] {
            bx(r, &mut out, Vec3::new(w, 0.05, 0.45), Quat::IDENTITY, Vec3::new(cc, 0.03, side * 3.25), meshes.cube, mats.accents[comp]);
        }
        // side walls + portholes
        for side in [-1.0f32, 1.0] {
            bx(r, &mut out, Vec3::new(w, 3.2, 0.3), Quat::IDENTITY, Vec3::new(cc, 1.5, side * 3.65), meshes.cube, mats.wall);
            for k in 0..3 {
                let px = x0 + 1.5 + k as f32 * 2.0;
                bx(r, &mut out, Vec3::new(0.95, 0.7, 0.06), Quat::IDENTITY, Vec3::new(px, 1.75, side * 3.47), meshes.cube, mats.porthole);
            }
        }
        // ceiling light strip + pipes
        bx(r, &mut out, Vec3::new(w * 0.7, 0.06, 0.3), Quat::IDENTITY, Vec3::new(cc, 2.98, 0.0), meshes.cube, mats.light_strip);
        for side in [-1.0f32, 1.0] {
            bx(r, &mut out, Vec3::new(w, 0.16, 0.16), Quat::IDENTITY, Vec3::new(cc, 2.82, side * 2.9), meshes.cube, mats.accents[comp]);
        }
        // compartment water
        let water = sim.compartments[comp].water;
        if water > 0.02 {
            let h = water * COMP_HEIGHT;
            bx(r, &mut out, Vec3::new(w - 0.3, h, 7.1), Quat::IDENTITY, Vec3::new(cc, h * 0.5, 0.0), meshes.cube, mats.water);
        }
        // fire flicker
        let fire = sim.compartments[comp].fire;
        if fire > 0.05 {
            for k in 0..3 {
                let fx = x0 + 1.2 + hash01((comp * 7 + k) as f32) * (w - 2.4);
                let s = (0.45 + 0.30 * (t * 11.0 + k as f32 * 2.1).sin().abs()) * fire;
                bx(r, &mut out, Vec3::new(s, s * 1.5, s), Quat::from_rotation_y(t * 3.0 + k as f32), Vec3::new(fx, 0.5 + s, -1.5 + k as f32 * 1.5), meshes.faceted, mats.fire);
            }
        }
    }

    // ---- Dividers and doors ----
    for i in 0..5 {
        let xb = COMP_BOUNDS[i + 1];
        for side in [-1.0f32, 1.0] {
            bx(r, &mut out, Vec3::new(0.25, 3.2, 2.95), Quat::IDENTITY, Vec3::new(xb, 1.5, side * 2.13), meshes.cube, mats.wall);
        }
        let open = sim.doors[i];
        let y = if open { 2.62 } else { 1.25 };
        bx(r, &mut out, Vec3::new(0.18, 2.5, 1.3), Quat::IDENTITY, Vec3::new(xb, y, 0.0), meshes.cube, mats.hull);
        bx(r, &mut out, Vec3::new(0.22, 0.18, 1.3), Quat::IDENTITY, Vec3::new(xb, if open { 2.62 } else { 1.25 }, 0.0), meshes.cube, mats.accents[i]);
    }
    // Airlock door at the bow (slides up while anyone is out on EVA).
    let airlock_open = sim.crew.iter().any(|c| c.outside);
    bx(r, &mut out, Vec3::new(0.3, 3.0, 7.6), Quat::IDENTITY, Vec3::new(18.1, 1.5, 0.0), meshes.cube, mats.wall);
    bx(r, &mut out, Vec3::new(0.2, 2.4, 1.5), Quat::IDENTITY, Vec3::new(18.25, if airlock_open { 2.6 } else { 1.2 }, 0.0), meshes.cube, mats.accents[5]);

    // ---- Stations and set dressing ----
    for (di, d) in sim.devices.iter().enumerate() {
        let pos = sim.device_pos(di);
        let screen_mat = match d.kind {
            DeviceKind::Reactor => mats.screen_amber,
            DeviceKind::MedStation => mats.screen_green,
            DeviceKind::Turret => mats.screen_amber,
            _ => mats.screen_cyan,
        };
        bx(r, &mut out, Vec3::new(1.5, 1.05, 0.5), Quat::IDENTITY, Vec3::new(pos.x, 0.55, pos.z), meshes.cube, mats.hull_dark);
        bx(r, &mut out, Vec3::new(1.25, 0.7, 0.08), Quat::IDENTITY, Vec3::new(pos.x, 1.42, pos.z + 0.3), meshes.cube, screen_mat);
        if d.kind == DeviceKind::Reactor {
            // glowing core behind the console
            let glow = 1.6 + 0.5 * sim.reactor_throttle;
            bx(r, &mut out, Vec3::new(glow, glow * 1.3, glow), Quat::from_rotation_y(t * 0.8), Vec3::new(pos.x, 1.5, pos.z - 0.9), meshes.faceted, mats.reactor_glow);
        }
        if d.kind == DeviceKind::Fabricator {
            bx(r, &mut out, Vec3::new(1.9, 0.5, 0.9), Quat::IDENTITY, Vec3::new(pos.x, 2.25, pos.z), meshes.cube, mats.accents[2]);
        }
    }
    // Med beds.
    for bz in [-2.4f32, 2.4] {
        bx(r, &mut out, Vec3::new(2.2, 0.45, 0.95), Quat::IDENTITY, Vec3::new(3.0, 0.35, bz), meshes.cube, mats.screen_green);
        bx(r, &mut out, Vec3::new(0.7, 0.25, 0.8), Quat::IDENTITY, Vec3::new(2.3, 0.65, bz), meshes.cube, mats.helmet);
    }
    // Cargo crates in the cargo hold.
    for k in 0..7 {
        let hx = hash01(k as f32 * 3.1);
        let hz = hash01(k as f32 * 7.7);
        let cx = -5.4 + hx * 4.8;
        let cz = -2.6 + hz * 5.2;
        let s = 0.7 + hash01(k as f32) * 0.5;
        bx(r, &mut out, Vec3::new(s, s, s), Quat::from_rotation_y(hx * 1.2), Vec3::new(cx, s * 0.5, cz), meshes.cube, mats.crate_mat);
    }

    // ---- Breaches ----
    for b in &sim.breaches {
        if b.patched {
            bx(r, &mut out, Vec3::new(0.9, 0.9, 0.1), Quat::IDENTITY, Vec3::new(b.pos.x, b.pos.y, b.pos.z.signum() * 3.42), meshes.cube, mats.hull);
        } else {
            bx(r, &mut out, Vec3::new(0.85, 0.85, 0.12), Quat::IDENTITY, Vec3::new(b.pos.x, b.pos.y, b.pos.z.signum() * 3.44), meshes.cube, mats.hole);
            // inflow stream falling to the deck
            bx(r, &mut out, Vec3::new(0.3, b.pos.y, 0.08), Quat::IDENTITY, Vec3::new(b.pos.x, b.pos.y * 0.5, b.pos.z.signum() * 3.3), meshes.cube, mats.water);
        }
    }

    // ---- Exterior theatre (EVA): seabed, rocks, kelp, minerals ----
    bx(r, &mut out, Vec3::new(95.0, 1.0, 75.0), Quat::IDENTITY, Vec3::new(38.0, -7.6, 0.0), meshes.cube, mats.seabed);
    for k in 0..12 {
        let px = 24.0 + hash01(k as f32 * 5.3) * 34.0;
        let pz = (hash01(k as f32 * 9.1) - 0.5) * 44.0;
        let s = 1.2 + hash01(k as f32 * 2.7) * 2.6;
        let py = -6.4 + hash01(k as f32 * 4.3) * 1.2;
        bx(r, &mut out, Vec3::new(s, s * 0.7, s * 0.9), Quat::from_rotation_y(hash01(k as f32) * 3.0), Vec3::new(px, py, pz), meshes.faceted, mats.rock);
        // kelp blades swaying beside the rock
        let sway = 0.25 * (t * 1.3 + k as f32).sin();
        bx(r, &mut out, Vec3::new(0.14, 2.2, 0.05), Quat::from_rotation_z(sway), Vec3::new(px + 1.0, py + 1.2, pz + 0.8), meshes.cube, mats.kelp);
    }
    for node in &sim.nodes {
        if node.amount == 0 {
            continue;
        }
        let s = 0.7 + node.amount as f32 * 0.18;
        for k in 0..3 {
            let tilt = Quat::from_rotation_z(-0.35 + k as f32 * 0.3) * Quat::from_rotation_y(k as f32 * 2.1);
            bx(
                r,
                &mut out,
                Vec3::new(0.5 * s, 1.5 * s, 0.5 * s),
                tilt,
                node.pos + Vec3::new((k as f32 - 1.0) * 0.5, 0.4, (k as f32 - 1.0) * 0.4),
                meshes.faceted,
                mats.mineral,
            );
        }
    }

    // ---- Crew bodies ----
    for (i, c) in sim.crew.iter().enumerate() {
        if hide_player && i == sim.player_id && c.alive {
            continue;
        }
        let suit = mats.suits[c.role as usize];
        let base = c.body_pos();
        let q = q_yaw(c.yaw);
        let body_y = if c.outside { 0.0 } else { -1.0 };
        let dead = !c.alive;
        let flat = if dead { Quat::from_rotation_z(1.35) * q } else { q };
        let at = |off: Vec3| base + rot_y(off, c.yaw) + Vec3::new(0.0, body_y, 0.0);
        // legs
        for side in [-0.14f32, 0.14] {
            bx(r, &mut out, Vec3::new(0.2, 0.55, 0.2), flat, at(Vec3::new(0.0, 0.28, side)), meshes.cube, suit);
        }
        // torso
        bx(r, &mut out, Vec3::new(0.34, 0.72, 0.55), flat, at(Vec3::new(0.0, 0.92, 0.0)), meshes.cube, suit);
        // head / helmet
        let head_mat = if c.outside { mats.helmet } else { mats.skin };
        let head_scale = if c.outside { 0.55 } else { 0.42 };
        bx(r, &mut out, Vec3::splat(head_scale), flat, at(Vec3::new(0.0, 1.52, 0.0)), meshes.sphere, head_mat);
        if c.outside {
            bx(r, &mut out, Vec3::new(0.3, 0.62, 0.48), flat, at(Vec3::new(-0.38, 1.0, 0.0)), meshes.cube, mats.helmet);
        }
        // role lamp stripe so crew read at a glance
        bx(r, &mut out, Vec3::new(0.36, 0.10, 0.57), flat, at(Vec3::new(0.0, 1.22, 0.0)), meshes.cube, mats.accents[match c.role {
            Role::Captain => 4,
            Role::Engineer => 0,
            Role::Mechanic => 1,
            Role::Medic => 3,
            Role::Security => 5,
        }]);
    }

    // ---- Creatures ----
    for c in &sim.creatures {
        creature_body(r, &mut out, sim, c, meshes, mats);
    }

    // ---- Particles ----
    for p in &particles.items {
        let s = p.size * (p.life / p.max_life).clamp(0.15, 1.0) * 2.0;
        bx(r, &mut out, Vec3::splat(s), Quat::IDENTITY, p.pos, meshes.cube, p.mat);
    }

    // ---- Weapon viewmodel (first person) ----
    if let Some((yaw, pitch)) = view {
        let eye = sim.crew[sim.player_id].eye_pos();
        let fwd = Vec3::new(pitch.cos() * yaw.cos(), pitch.sin(), pitch.cos() * yaw.sin());
        let right = Vec3::new(-yaw.sin(), 0.0, yaw.cos());
        let up = right.cross(fwd).normalize();
        let gun = eye + fwd * 0.55 + right * 0.30 - up * 0.24;
        let q = Quat::from_rotation_y(-yaw) * Quat::from_rotation_x(-pitch);
        bx(r, &mut out, Vec3::new(0.62, 0.15, 0.13), q, gun, meshes.cube, mats.weapon);
        bx(r, &mut out, Vec3::new(0.5, 0.07, 0.07), q, gun + fwd * 0.5 + up * 0.05, meshes.cube, mats.hull_dark);
        bx(r, &mut out, Vec3::new(0.10, 0.26, 0.10), q, gun - fwd * 0.15 - up * 0.16, meshes.cube, mats.weapon);
        if sim.muzzle > 0.0 {
            bx(r, &mut out, Vec3::splat(0.34), q, gun + fwd * 0.85 + up * 0.05, meshes.faceted, mats.muzzle);
        }
    }

    out
}

fn hash01(seed: f32) -> f32 {
    let v = (seed * 43758.5453).sin().abs();
    v - v.floor()
}

fn turret_yaw(sim: &Sim) -> f32 {
    let mut best: Option<(f32, f32)> = None;
    for c in &sim.creatures {
        if c.pos.x > 18.0 {
            let d = (c.pos - Vec3::new(15.0, 4.0, 0.0)).length();
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((c.pos.z.atan2(c.pos.x - 15.0), d));
            }
        }
    }
    best.map(|(y, _)| y).unwrap_or(0.0)
}

fn creature_body(
    r: &Renderer,
    out: &mut Vec<RenderObject>,
    sim: &Sim,
    c: &Creature,
    meshes: &Meshes,
    mats: &Mats,
) {
    let t = sim.time;
    // Face the nearest crew member (inside) or the submarine (outside).
    let target = if c.pos.x > 18.0 {
        Vec3::new(18.0, c.pos.y, 0.0)
    } else {
        sim.crew
            .iter()
            .filter(|cr| cr.alive && !cr.outside)
            .min_by_key(|cr| ((cr.x - c.pos.x).powi(2) + (cr.z - c.pos.z).powi(2)) as i32)
            .map(|cr| cr.body_pos())
            .unwrap_or(Vec3::new(0.0, 1.0, 0.0))
    };
    let yaw = (target.z - c.pos.z).atan2(target.x - c.pos.x);
    let q = q_yaw(yaw);
    let at = |off: Vec3| c.pos + rot_y(off, yaw);
    match c.kind {
        CreatureKind::Crawler => {
            bx(r, out, Vec3::new(1.15, 0.55, 0.8), q, at(Vec3::ZERO), meshes.faceted, mats.flesh);
            bx(r, out, Vec3::splat(0.42), q, at(Vec3::new(0.62, 0.1, 0.0)), meshes.faceted, mats.flesh_dark);
            for k in 0..6 {
                let side = if k % 2 == 0 { -1.0 } else { 1.0 };
                let fx = 0.35 - (k / 2) as f32 * 0.35;
                let swing = 0.5 * (t * 9.0 + c.seed + k as f32).sin();
                let lq = q * Quat::from_rotation_z(side * (0.7 + swing * 0.2));
                bx(r, out, Vec3::new(0.07, 0.55, 0.07), lq, at(Vec3::new(fx, -0.2, side * 0.45)), meshes.cube, mats.flesh_dark);
            }
        }
        CreatureKind::Spitter => {
            bx(r, out, Vec3::new(1.7, 1.35, 1.3), q, at(Vec3::ZERO), meshes.faceted, mats.flesh_dark);
            bx(r, out, Vec3::new(0.8, 0.8, 0.7), q * Quat::from_rotation_z(-0.5), at(Vec3::new(0.95, 0.45, 0.0)), meshes.faceted, mats.flesh);
            for k in 0..3 {
                bx(r, out, Vec3::new(0.22, 0.7, 0.22), q * Quat::from_rotation_z(-0.3), at(Vec3::new(-0.4 + k as f32 * 0.4, 0.75, 0.0)), meshes.cube, mats.mineral);
            }
            // stinger tail
            bx(r, out, Vec3::new(1.2, 0.3, 0.3), q * Quat::from_rotation_y(0.4 * (t * 2.0 + c.seed).sin()), at(Vec3::new(-1.3, 0.2, 0.0)), meshes.faceted, mats.flesh_dark);
        }
        CreatureKind::Raptor => {
            bx(r, out, Vec3::new(3.4, 1.5, 1.5), q, at(Vec3::ZERO), meshes.faceted, mats.raptor);
            bx(r, out, Vec3::new(1.2, 0.85, 1.0), q, at(Vec3::new(2.0, -0.1, 0.0)), meshes.faceted, mats.flesh_dark);
            for k in 0..3 {
                bx(r, out, Vec3::new(0.5 - k as f32 * 0.1, 0.5, 0.5), q * Quat::from_rotation_y(0.3 * (t * 3.0 + k as f32).sin()), at(Vec3::new(-1.9 - k as f32 * 0.55, 0.1, 0.0)), meshes.faceted, mats.raptor);
            }
            for k in 0..4 {
                bx(r, out, Vec3::new(0.16, 0.8, 0.5), q * Quat::from_rotation_z(-0.35), at(Vec3::new(-1.0 + k as f32 * 0.65, 0.95, 0.0)), meshes.cube, mats.flesh_dark);
            }
            for side in [-1.0f32, 1.0] {
                bx(r, out, Vec3::new(1.1, 0.18, 0.7), q * Quat::from_rotation_x(side * 0.5 * (t * 4.0).sin()), at(Vec3::new(0.3, -0.3, side * 1.0)), meshes.cube, mats.raptor);
            }
        }
    }
}
