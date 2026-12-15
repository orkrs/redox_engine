//! Nav + physics + animation combo demo (F14-02): click-to-move hero.
//!
//! A skinned agent (procedural `demo_rig`) walks a navmesh floor under
//! `redox_nav` avoidance, moves through a Rapier character controller
//! (`redox_physics`), and runs its walk clip from `redox_anim`. Clicking the
//! floor sets a new `NavTarget`; Q/E orbit the follow camera.
//!
//! Run:       cargo run --example demo_nav -p redox_core --release
//! Self-test: cargo run --example demo_nav -p redox_core --release -- --selftest
//!            (headless: simulates the walk to a far target, exits non-zero
//!            if the hero does not arrive)

// Demo code: panicking on setup failure is acceptable here.
#![allow(clippy::unwrap_used)]

#[path = "common/renderdoc.rs"]
mod renderdoc;

use std::time::Instant;

use rapier3d::prelude::{ColliderBuilder, RigidBodyBuilder};
use redox_anim::procedural::demo_rig;
use redox_anim::{Animator, Pose, SkinnedModel};
use redox_core::config::EngineConfig;
use redox_core::window::RunClosure;
use redox_core::window::create_window;
use redox_ecs::World;
use redox_input::InputState;
use redox_math::{Aabb, Mat4, Quat, Transform, Vec3};
use redox_nav::{
    AgentClass, AgentParams, NavAgent, NavAreaId, NavData, NavPolygon, NavTarget, NavTile,
    NavWorld, nav_avoid_system, nav_move_system,
};
use redox_physics::context::PhysicsContext;
use redox_physics::sync::{sync_from_physics, sync_to_physics, tick_physics};
use redox_physics::{CharacterController, Collider, Kinematic, RigidBody};
use redox_render::camera::Camera;
use redox_render::context::RenderContext;
use redox_render::frame::FrameView;
use redox_render::light::{DirectionalLight, LightScene};
use redox_render::material::Material;
use redox_render::mesh::primitive;
use redox_render::{RenderObject, Renderer, SkinnedMeshBinding};
use winit::event::{ElementState, MouseButton};
use winit::keyboard::KeyCode;

const DT: f32 = 1.0 / 60.0;
/// Capsule centre height above the feet (half-height 0.4 + radius 0.3).
const CENTRE_ABOVE_FEET: f32 = 0.7;
const FLOOR_W: f32 = 30.0;
const FLOOR_D: f32 = 12.0;

/// The shared 30x12 m walkable floor as baked nav data (1 m cells).
fn floor_data() -> NavData {
    let cols = FLOOR_W as u16;
    let rows = FLOOR_D as u16;
    let stride = cols + 1;
    let mut vertices = Vec::new();
    for r in 0..=rows {
        for c in 0..=cols {
            vertices.push([f32::from(c), 0.0, f32::from(r)]);
        }
    }
    let at = |c: u16, r: u16| r * stride + c;
    let mut polygons = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            polygons.push(NavPolygon {
                indices: vec![at(c, r), at(c, r + 1), at(c + 1, r + 1), at(c + 1, r)],
                area: NavAreaId::WALKABLE,
            });
        }
    }
    NavData {
        agent: AgentParams::default(),
        tile_size: 16.0,
        tiles: vec![NavTile {
            coord: (0, 0),
            vertices,
            polygons,
        }],
    }
}

fn spawn_body(
    world: &mut World,
    translation: Vec3,
    body: RigidBodyBuilder,
    collider: ColliderBuilder,
) -> redox_ecs::Entity {
    let e = world.spawn();
    world.add_component(e, Transform::from_translation(translation));
    let mut phys = world.remove_resource::<PhysicsContext>().unwrap();
    let (bh, cols) = phys
        .add_rigid_body(e, body.translation(translation), vec![collider])
        .unwrap();
    world.insert_resource(phys);
    world.add_component(e, RigidBody { handle: bh });
    world.add_component(e, Collider { handle: cols[0] });
    e
}

/// Builds the simulation world: physics floor + hero controller + navmesh.
fn build_world() -> (World, redox_ecs::Entity) {
    let mut world = World::new();
    world.insert_resource(PhysicsContext::new(Vec3::new(0.0, -9.81, 0.0)));
    world.insert_resource(NavWorld::from_data(&floor_data()).unwrap());

    // Static physics floor matching the navmesh extent.
    spawn_body(
        &mut world,
        Vec3::new(FLOOR_W / 2.0, -0.25, FLOOR_D / 2.0),
        RigidBodyBuilder::fixed(),
        ColliderBuilder::cuboid(FLOOR_W / 2.0, 0.25, FLOOR_D / 2.0),
    );

    // Hero: kinematic capsule + character controller + nav components.
    let start = Vec3::new(2.0, CENTRE_ABOVE_FEET, 6.0);
    let hero = spawn_body(
        &mut world,
        start,
        RigidBodyBuilder::kinematic_position_based(),
        ColliderBuilder::capsule_y(0.4, 0.3),
    );
    world.add_component(hero, Kinematic);
    world.add_component(
        hero,
        CharacterController {
            ..Default::default()
        },
    );
    world.add_component(
        hero,
        NavAgent {
            class: AgentClass(0),
            radius: 0.3,
            height: 1.8,
            speed: 3.0,
            accel: 8.0,
        },
    );
    world.add_component(hero, NavTarget(Vec3::new(27.0, 0.0, 6.0)));
    (world, hero)
}

/// One simulation tick: avoidance decides, move applies, physics steps.
///
/// The nav backend works in feet space (poses on the mesh, y=0) while the
/// physics Transform carries the capsule centre, so the hero's Transform is
/// lowered to feet level for the nav calls and restored before physics
/// sync — otherwise the backend reports the agent OffMesh and desired
/// velocities stay zero.
fn tick(world: &mut World, hero: redox_ecs::Entity) {
    if let Some(t) = world.get_component_mut::<Transform>(hero) {
        t.translation.y -= CENTRE_ABOVE_FEET;
    }
    nav_avoid_system(world, DT);
    nav_move_system(world, DT);
    if let Some(t) = world.get_component_mut::<Transform>(hero) {
        t.translation.y += CENTRE_ABOVE_FEET;
    }
    sync_to_physics(world);
    tick_physics(world, DT);
    sync_from_physics(world);
}

fn hero_feet(world: &World, hero: redox_ecs::Entity) -> Vec3 {
    let t = world.get_component::<Transform>(hero).unwrap().translation;
    Vec3::new(t.x, t.y - CENTRE_ABOVE_FEET, t.z)
}

fn selftest() -> bool {
    let (mut world, hero) = build_world();
    let goal = Vec3::new(27.0, 0.0, 6.0);
    let mut ticks = 0;
    for _ in 0..60 * 20 {
        tick(&mut world, hero);
        ticks += 1;
        if hero_feet(&world, hero).distance(goal) < 1.0 {
            break;
        }
    }
    let feet = hero_feet(&world, hero);
    let arrived = feet.distance(goal) < 1.0;
    println!(
        "selftest: hero at {feet:?} after {ticks} ticks, goal {goal:?} -> {}",
        if arrived { "ARRIVED" } else { "FAILED" }
    );
    arrived
}

struct HeroVisual {
    model: SkinnedModel,
    binding: SkinnedMeshBinding,
    animator: Animator,
    material: usize,
    skin: Vec<Mat4>,
    anim_time: f32,
}

impl HeroVisual {
    fn new(r: &mut Renderer) -> Self {
        let model = demo_rig();
        let bind = model
            .geometry
            .positions
            .iter()
            .fold(Aabb::empty(), |b, p| b.expand(Vec3::from(*p)));
        let margin = 2.0 * bind.half_extents().max_element();
        let binding = SkinnedMeshBinding::new(r, &model.geometry, margin);
        let mut material = Material::solid(Vec3::new(0.85, 0.45, 0.25));
        material.roughness = 0.55;
        let material = r.add_material(material);
        // Walk clip by name when present, else the middle clip.
        let clip = model
            .clips
            .iter()
            .position(|c| c.name.to_ascii_lowercase().contains("walk"))
            .unwrap_or(if model.clips.len() > 1 { 1 } else { 0 });
        Self {
            model,
            binding,
            animator: Animator {
                clip,
                ..Default::default()
            },
            material,
            skin: Vec::new(),
            anim_time: 0.0,
        }
    }

    fn update(&mut self, r: &Renderer, feet: Vec3, moving: bool) {
        if moving {
            self.anim_time += DT * 1.6;
        }
        self.animator.time = self.anim_time;
        let local = self
            .animator
            .evaluate(&self.model.skeleton, &self.model.clips);
        Pose::from_local(&self.model.skeleton, &local)
            .skin_matrices_into(&self.model.skeleton, &mut self.skin);
        if !self.binding.update_gpu(r, &self.skin) && !self.binding.update(r, &self.skin) {
            log::warn!("hero skinning update rejected");
        }
        let _ = feet;
    }
}

fn main() {
    env_logger::init();
    redox_profile::init();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        std::process::exit(if selftest() { 0 } else { 1 });
    }
    windowed();
}

fn windowed() {
    let config = EngineConfig {
        window_title: "RedOx — nav demo (click floor to walk)".to_string(),
        ..Default::default()
    };
    let (event_loop, window) = create_window(&config);
    let mut ctx = pollster::block_on(RenderContext::new(
        window.clone(),
        config.wgpu_present_mode(),
    ));
    ctx.set_render_scale(config.render_scale);
    ctx.set_aa_sharp(config.aa_sharp);
    ctx.set_ssao_enabled(true);
    ctx.bloom_enabled = true;
    ctx.set_exposure(0.95);

    let (mut world, hero) = build_world();
    let mut visual = HeroVisual::new(&mut ctx);
    let floor_mesh = ctx.upload_mesh(&primitive::create_cube());
    let floor_mat = ctx.add_material(Material::solid(Vec3::new(0.32, 0.38, 0.34)));
    let crate_mat = ctx.add_material(Material::solid(Vec3::new(0.55, 0.38, 0.22)));
    let target_mesh = ctx.upload_mesh(&primitive::create_sphere(0.16, 16));
    let mut target_mat = Material::solid(Vec3::new(0.2, 0.9, 0.4));
    target_mat.emissive = Vec3::new(0.4, 1.8, 0.8);
    let target_mat = ctx.add_material(target_mat);

    let mut sun =
        DirectionalLight::new(Vec3::new(-0.45, 1.0, 0.55), Vec3::new(1.0, 0.94, 0.84), 2.2);
    sun.soft_shadows = false;
    sun.vsm = true;
    let lights = LightScene {
        directional: sun,
        ambient: Vec3::new(0.12, 0.14, 0.17),
        points: vec![],
        spots: vec![],
    };

    let mut input = InputState::new();
    let renderdoc = renderdoc::try_load();
    let mut capture_next = false;
    let mut yaw = 0.6f32;
    let mut cursor_px = (0.0f32, 0.0f32);
    let mut clicked = false;
    let mut last = Instant::now();

    event_loop
        .run_closure(move |event, elwt| match event {
            winit::event::Event::NewEvents(_) => input.begin_frame(),
            winit::event::Event::WindowEvent { event, .. } => {
                input.process_window_event(&event);
                match &event {
                    winit::event::WindowEvent::KeyboardInput { event: key, .. }
                        if key.state == ElementState::Pressed && !key.repeat =>
                    {
                        if let winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::F9) =
                            key.physical_key
                        {
                            capture_next = true;
                        }
                    }
                    winit::event::WindowEvent::CursorMoved { position, .. } => {
                        cursor_px = (position.x as f32, position.y as f32);
                    }
                    winit::event::WindowEvent::MouseInput {
                        state: ElementState::Pressed,
                        button: MouseButton::Left,
                        ..
                    } => clicked = true,
                    _ => {}
                }
                match event {
                    winit::event::WindowEvent::CloseRequested => elwt.exit(),
                    winit::event::WindowEvent::Resized(size) => ctx.resize(size.width, size.height),
                    winit::event::WindowEvent::RedrawRequested => {
                        if input.keyboard.is_pressed(KeyCode::Escape) {
                            elwt.exit();
                        }
                        if std::mem::take(&mut capture_next) {
                            match &renderdoc {
                                Some(doc) => renderdoc::trigger_capture(doc),
                                None => log::warn!("renderdoc: F9 pressed but library not loaded"),
                            }
                        }
                        let dt = last.elapsed().as_secs_f32().min(0.05);
                        last = Instant::now();
                        let _ = dt;
                        if input.keyboard.is_pressed(KeyCode::KeyQ) {
                            yaw += 1.8 * DT;
                        }
                        if input.keyboard.is_pressed(KeyCode::KeyE) {
                            yaw -= 1.8 * DT;
                        }

                        let feet_before = hero_feet(&world, hero);
                        // Click-to-target: unproject through the follow camera onto y=0.
                        if std::mem::take(&mut clicked) {
                            if let Some(point) = floor_pick(&ctx, feet_before, yaw, cursor_px) {
                                world.add_component(hero, NavTarget(point));
                            }
                        }
                        tick(&mut world, hero);
                        let feet = hero_feet(&world, hero);
                        let moving = feet_before.distance(feet) > 0.0005
                            || world.get_component::<NavTarget>(hero).is_some();
                        visual.update(&ctx, feet, moving);

                        let (cam_pos, cam_rot) = follow_pose(feet, yaw);
                        let camera = Camera::new(
                            0.9,
                            ctx.config.width as f32 / ctx.config.height as f32,
                            0.1,
                            120.0,
                        );
                        ctx.camera_uniform.update(&camera, cam_pos, cam_rot);
                        ctx.update_camera_buffer();

                        let target = world
                            .get_component::<NavTarget>(hero)
                            .map(|t| t.0)
                            .unwrap_or(feet);
                        let mut objects = Vec::with_capacity(4);
                        objects.push(flat_object(
                            &ctx,
                            Mat4::from_scale_rotation_translation(
                                Vec3::new(FLOOR_W, 0.5, FLOOR_D),
                                Quat::IDENTITY,
                                Vec3::new(FLOOR_W / 2.0, -0.25, FLOOR_D / 2.0),
                            ),
                            floor_mesh,
                            floor_mat,
                        ));
                        objects.push(flat_object(
                            &ctx,
                            Mat4::from_translation(Vec3::new(target.x, 0.35, target.z)),
                            target_mesh,
                            target_mat,
                        ));
                        for (x, z) in [(8.0_f32, 3.0_f32), (20.0, 9.0), (14.0, 8.0)] {
                            objects.push(flat_object(
                                &ctx,
                                Mat4::from_scale_rotation_translation(
                                    Vec3::splat(1.2),
                                    Quat::from_rotation_y(0.4),
                                    Vec3::new(x, 0.6, z),
                                ),
                                floor_mesh,
                                crate_mat,
                            ));
                        }
                        let facing = follow_yaw(feet_before, feet, yaw);
                        let model = Mat4::from_scale_rotation_translation(
                            Vec3::ONE,
                            Quat::from_rotation_y(facing),
                            feet,
                        );
                        objects.push(RenderObject {
                            id: objects.len() as u32,
                            shadow_class: redox_render::shadow::ShadowClass::Auto,
                            deforms: false,
                            pose_version: 0,
                            model_matrix: model,
                            color: [1.0; 4],
                            mesh_index: visual.binding.mesh_slot,
                            material_index: visual.material,
                            bounds: visual.binding.bounds.transform(model),
                        });

                        let fv = FrameView::new(&camera, &objects, &lights);
                        let output = match redox_render::acquire_surface_texture(ctx.surface()) {
                            Ok(o) => o,
                            Err(
                                redox_render::SurfaceError::Outdated
                                | redox_render::SurfaceError::Lost,
                            ) => {
                                let (w, h) = (ctx.config.width, ctx.config.height);
                                ctx.resize(w, h);
                                return;
                            }
                            Err(
                                redox_render::SurfaceError::Timeout
                                | redox_render::SurfaceError::Occluded,
                            ) => return,
                            Err(redox_render::SurfaceError::Validation) => {
                                elwt.exit();
                                return;
                            }
                        };
                        let view = output.texture.create_view(&Default::default());
                        ctx.render_frame_view(&fv, &view).unwrap();
                        ctx.queue().present(output);
                        redox_profile::frame_mark();
                    }
                    _ => {}
                }
            }
            winit::event::Event::AboutToWait => window.request_redraw(),
            _ => {}
        })
        .unwrap();
}

fn flat_object(r: &Renderer, model: Mat4, mesh: usize, material: usize) -> RenderObject {
    let bounds = r.get_mesh_bounds(mesh).map_or(
        Aabb {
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

fn follow_pose(feet: Vec3, yaw: f32) -> (Vec3, Quat) {
    let back = Vec3::new(yaw.sin(), 0.0, yaw.cos()) * 7.0;
    let pos = feet + back + Vec3::new(0.0, 3.2, 0.0);
    let forward = (feet + Vec3::new(0.0, 1.2, 0.0) - pos).normalize();
    (pos, Quat::from_rotation_arc(Vec3::NEG_Z, forward))
}

fn follow_yaw(before: Vec3, after: Vec3, fallback: f32) -> f32 {
    let d = after - before;
    if d.length_squared() > 1e-8 {
        d.x.atan2(d.z)
    } else {
        fallback + std::f32::consts::PI
    }
}

/// Intersects the camera ray through `cursor_px` (physical pixels) with y=0.
fn floor_pick(ctx: &RenderContext, feet: Vec3, yaw: f32, cursor_px: (f32, f32)) -> Option<Vec3> {
    let (pos, rot) = follow_pose(feet, yaw);
    let (w, h) = (ctx.config.width as f32, ctx.config.height as f32);
    let ndc = Vec3::new(
        cursor_px.0 / w * 2.0 - 1.0,
        1.0 - cursor_px.1 / h * 2.0,
        0.0,
    );
    let tan_half = (0.9f32 * 0.5).tan();
    let fwd = rot * Vec3::NEG_Z;
    let right = rot * Vec3::X;
    let up = rot * Vec3::Y;
    let dir = (fwd + right * ndc.x * tan_half * (w / h) + up * ndc.y * tan_half).normalize();
    if dir.y >= -1e-4 {
        return None;
    }
    let t = -pos.y / dir.y;
    let hit = pos + dir * t;
    (hit.x >= 0.0 && hit.x <= FLOOR_W && hit.z >= 0.0 && hit.z <= FLOOR_D)
        .then_some(Vec3::new(hit.x, 0.0, hit.z))
}
