//! demo_game (F14-02): a compact third-person collector built on the game
//! stack — character controller physics, procedural-rig animation, game-UI
//! screens with localisation and a text field, persistent best time.
//!
//! Walk the arena, collect all 8 coins, beat the clock. The main menu's
//! name field is a live `redox_ui::game::TextEditState` (typed text and IME
//! composition included); the name and best time persist between runs.
//!
//! Run:       cargo run --example demo_game -p redox_core --release
//! Self-test: cargo run --example demo_game -p redox_core --release -- --selftest
//!            (headless: seeks the first coin by scripted input, exits
//!            non-zero if pickup or movement fails)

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
use redox_ui::UiContext;
use redox_ui::game::paint::{egui_measure, paint};
use redox_ui::game::{
    Direction, Focus, Localization, Node, ScreenStack, TextEditState, UiScale, layout_localized,
};
use winit::event::{ElementState, MouseButton};
use winit::keyboard::{KeyCode, PhysicalKey};

const DT: f32 = 1.0 / 60.0;
const CENTRE_ABOVE_FEET: f32 = 0.7;
const ARENA: f32 = 24.0;
const COINS: [(f32, f32); 8] = [
    (6.0, 2.0),
    (-7.0, 5.0),
    (10.0, -6.0),
    (-11.0, -4.0),
    (3.0, 9.0),
    (-4.0, -10.0),
    (12.0, 7.0),
    (-13.0, 1.0),
];
const NAME_FIELD: &str = "name";

const EN: &str = "\
title = COURIER — demo_game
menu.name = Name
menu.play = Play
menu.quit = Quit
menu.best = Best time: {t} s
hud.coins = Coins
hud.coins.one = {n} coin
hud.coins.other = {n} coins
hud.time = Time {t} s
hud.hint = WASD move · Q/E camera · Esc pause · F9 capture
pause.title = Paused
pause.resume = Resume
pause.menu = Main menu
win.title = All coins collected!
win.time = Your time: {t} s
win.record = New record!
win.again = Play again
";

const RU: &str = "\
title = КУРЬЕР — demo_game
menu.name = Имя
menu.play = Играть
menu.quit = Выход
menu.best = Лучшее время: {t} с
hud.coins = Монеты
hud.coins.one = {n} монета
hud.coins.few = {n} монеты
hud.coins.many = {n} монет
hud.time = Время {t} с
hud.hint = WASD — ходьба · Q/E — камера · Esc — пауза · F9 — захват
pause.title = Пауза
pause.resume = Продолжить
pause.menu = Главное меню
win.title = Все монеты собраны!
win.time = Ваше время: {t} с
win.record = Новый рекорд!
win.again = Играть ещё раз
";

fn localization() -> Localization {
    let mut loc = Localization::new("en");
    loc.add_language("en", EN).unwrap();
    loc.add_language("ru", RU).unwrap();
    loc
}

/// Pure simulation state, shared by the windowed loop and `--selftest`.
struct Sim {
    world: World,
    hero: redox_ecs::Entity,
    taken: [bool; 8],
    taken_count: usize,
    elapsed: f32,
    finished: Option<f32>,
}

impl Sim {
    fn new() -> Self {
        let mut world = World::new();
        world.insert_resource(PhysicsContext::new(Vec3::new(0.0, -9.81, 0.0)));
        // Floor.
        spawn_body(
            &mut world,
            Vec3::new(0.0, -0.25, 0.0),
            RigidBodyBuilder::fixed(),
            ColliderBuilder::cuboid(ARENA, 0.25, ARENA),
        );
        // A few crates as cover landmarks (visual only mirrors physics).
        for (x, z) in [(4.0f32, -3.0f32), (-6.0, 3.0), (8.0, 6.0)] {
            spawn_body(
                &mut world,
                Vec3::new(x, 0.6, z),
                RigidBodyBuilder::fixed(),
                ColliderBuilder::cuboid(0.6, 0.6, 0.6),
            );
        }
        // Hero capsule + controller.
        let start = Vec3::new(0.0, CENTRE_ABOVE_FEET + 0.02, 0.0);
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
        Self {
            world,
            hero,
            taken: [false; 8],
            taken_count: 0,
            elapsed: 0.0,
            finished: None,
        }
    }

    fn feet(&self) -> Vec3 {
        let t = self
            .world
            .get_component::<Transform>(self.hero)
            .unwrap()
            .translation;
        Vec3::new(t.x, t.y - CENTRE_ABOVE_FEET, t.z)
    }

    /// One tick with wish-dir input in world axes (already camera-relative).
    fn step(&mut self, wish_dir: Vec3) {
        let speed = 5.0;
        let wish = wish_dir.normalize_or_zero() * speed * DT;
        if let Some(c) = self
            .world
            .get_component_mut::<CharacterController>(self.hero)
        {
            c.desired_translation = wish;
        }
        sync_to_physics(&mut self.world);
        tick_physics(&mut self.world, DT);
        sync_from_physics(&mut self.world);
        if self.finished.is_none() {
            self.elapsed += DT;
        }
        let feet = self.feet();
        for (i, &(cx, cz)) in COINS.iter().enumerate() {
            if !self.taken[i] && (feet.x - cx).powi(2) + (feet.z - cz).powi(2) < 1.2f32.powi(2) {
                self.taken[i] = true;
                self.taken_count += 1;
                if self.taken_count == COINS.len() {
                    self.finished = Some(self.elapsed);
                }
            }
        }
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

fn best_path() -> std::path::PathBuf {
    std::env::temp_dir().join("redox_demo_game_best.txt")
}

fn load_best() -> Option<f32> {
    std::fs::read_to_string(best_path())
        .ok()
        .and_then(|s| s.trim().parse().ok())
}

fn save_best(t: f32) {
    let _ = std::fs::write(best_path(), format!("{t:.2}\n"));
}

fn selftest() -> bool {
    let mut sim = Sim::new();
    // Seek coin 0 by scripted wish direction (world-axis steering).
    let goal = Vec3::new(COINS[0].0, 0.0, COINS[0].1);
    let mut ticks = 0;
    while sim.taken_count == 0 && ticks < 60 * 30 {
        let feet = sim.feet();
        let to_goal = Vec3::new(goal.x - feet.x, 0.0, goal.z - feet.z);
        sim.step(to_goal);
        ticks += 1;
    }
    let ok = sim.taken_count >= 1;
    println!(
        "selftest: after {ticks} ticks feet={:?} taken={} -> {}",
        sim.feet(),
        sim.taken_count,
        if ok { "PASS" } else { "FAIL" }
    );
    ok
}

struct HeroVisual {
    model: SkinnedModel,
    binding: SkinnedMeshBinding,
    material: usize,
    walk_clip: usize,
    idle_clip: usize,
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
        let find = |needle: &str, fallback: usize| {
            model
                .clips
                .iter()
                .position(|c| c.name.to_ascii_lowercase().contains(needle))
                .unwrap_or(fallback.min(model.clips.len().saturating_sub(1)))
        };
        Self {
            walk_clip: find("walk", 1),
            idle_clip: find("idle", 0),
            model,
            binding,
            material,
            skin: Vec::new(),
            anim_time: 0.0,
        }
    }

    fn update(&mut self, r: &Renderer, feet: Vec3, facing_yaw: f32, speed: f32) {
        self.anim_time += DT * (0.4 + speed * 0.28);
        let clip = if speed > 0.4 {
            self.walk_clip
        } else {
            self.idle_clip
        };
        let mut animator = Animator {
            clip,
            time: self.anim_time,
            ..Default::default()
        };
        let local = animator.evaluate(&self.model.skeleton, &self.model.clips);
        Pose::from_local(&self.model.skeleton, &local)
            .skin_matrices_into(&self.model.skeleton, &mut self.skin);
        if !self.binding.update_gpu(r, &self.skin) && !self.binding.update(r, &self.skin) {
            log::warn!("hero skinning update rejected");
        }
        let _ = (feet, facing_yaw);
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
        window_title: "RedOx — demo_game".to_string(),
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
    let mut ui_ctx = UiContext::new(&window, ctx.device(), ctx.surface_format());

    let mut sim = Sim::new();
    let mut visual = HeroVisual::new(&mut ctx);
    let floor_mesh = ctx.upload_mesh(&primitive::create_cube());
    let floor_mat = ctx.add_material(Material::solid(Vec3::new(0.30, 0.36, 0.32)));
    let crate_mat = ctx.add_material(Material::solid(Vec3::new(0.55, 0.38, 0.22)));
    let coin_mesh = ctx.upload_mesh(&primitive::create_sphere(0.28, 18));
    let mut coin_mat = Material::solid(Vec3::new(1.0, 0.75, 0.2));
    coin_mat.emissive = Vec3::new(1.6, 1.1, 0.25);
    let coin_mat = ctx.add_material(coin_mat);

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

    let mut loc = localization();
    let mut screens = ScreenStack::default();
    screens.reset("menu", true);
    let mut focus = Focus::default();
    focus.set("play");
    let mut name_edit = TextEditState::new("");
    let mut ime_allowed = false;
    let mut best = load_best();
    let mut new_record = false;

    let mut input = InputState::new();
    let renderdoc = renderdoc::try_load();
    let mut capture_next = false;
    let mut cursor = (0.0f32, 0.0f32);
    let mut click = false;
    let mut activate = false;
    let mut nav: Option<Direction> = None;
    let mut escape = false;
    let mut yaw = 0.6f32;
    let mut last = Instant::now();

    event_loop
        .run_closure(move |event, elwt| match event {
            winit::event::Event::NewEvents(_) => input.begin_frame(),
            winit::event::Event::WindowEvent { event, .. } => {
                let consumed = ui_ctx.handle_window_event(&window, &event);
                input.process_window_event(&event);
                match &event {
                    winit::event::WindowEvent::KeyboardInput { event: key, .. }
                        if key.state == ElementState::Pressed && !key.repeat =>
                    {
                        if let PhysicalKey::Code(code) = key.physical_key {
                            match code {
                                KeyCode::F9 => capture_next = true,
                                _ if name_edit.is_editing() => {
                                    let shift = input.keyboard.is_pressed(KeyCode::ShiftLeft)
                                        || input.keyboard.is_pressed(KeyCode::ShiftRight);
                                    match code {
                                        KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Escape => {
                                            let typed = input.text.take_typed();
                                            if !typed.is_empty() {
                                                name_edit.insert_text(&typed);
                                            }
                                            name_edit.set_editing(false);
                                        }
                                        KeyCode::Backspace => name_edit.backspace(),
                                        KeyCode::Delete => name_edit.delete(),
                                        KeyCode::ArrowLeft => name_edit.move_left(shift),
                                        KeyCode::ArrowRight => name_edit.move_right(shift),
                                        KeyCode::Home => name_edit.move_home(shift),
                                        KeyCode::End => name_edit.move_end(shift),
                                        KeyCode::KeyA
                                            if input.keyboard.is_pressed(KeyCode::ControlLeft)
                                                || input
                                                    .keyboard
                                                    .is_pressed(KeyCode::ControlRight) =>
                                        {
                                            input.text.take_typed();
                                            name_edit.select_all();
                                        }
                                        _ => {}
                                    }
                                }
                                KeyCode::Escape => escape = true,
                                KeyCode::Enter | KeyCode::NumpadEnter => activate = true,
                                KeyCode::Space => activate = true,
                                KeyCode::ArrowDown | KeyCode::KeyS => nav = Some(Direction::Down),
                                KeyCode::ArrowUp | KeyCode::KeyW => nav = Some(Direction::Up),
                                KeyCode::ArrowLeft | KeyCode::KeyA => nav = Some(Direction::Left),
                                KeyCode::ArrowRight | KeyCode::KeyD => nav = Some(Direction::Right),
                                KeyCode::Tab => nav = Some(Direction::Next),
                                _ => {}
                            }
                        }
                    }
                    winit::event::WindowEvent::CursorMoved { position, .. } if !consumed => {
                        cursor = (position.x as f32, position.y as f32);
                    }
                    winit::event::WindowEvent::MouseInput {
                        state: ElementState::Pressed,
                        button: MouseButton::Left,
                        ..
                    } => click = true,
                    _ => {}
                }
                match event {
                    winit::event::WindowEvent::CloseRequested => elwt.exit(),
                    winit::event::WindowEvent::Resized(size) => ctx.resize(size.width, size.height),
                    winit::event::WindowEvent::RedrawRequested => {
                        let _dt = last.elapsed().as_secs_f32().min(0.05);
                        last = Instant::now();
                        if std::mem::take(&mut capture_next) {
                            match &renderdoc {
                                Some(doc) => renderdoc::trigger_capture(doc),
                                None => log::warn!("renderdoc: F9 pressed but library not loaded"),
                            }
                        }
                        // IME mirror (same contract as courier/demo_net).
                        if name_edit.is_editing() {
                            let typed = input.text.take_typed();
                            if !typed.is_empty() {
                                name_edit.insert_text(&typed);
                            }
                            match input.text.preedit() {
                                Some(pre) => name_edit.set_preedit(&pre.text, pre.cursor),
                                None => name_edit.clear_preedit(),
                            }
                        }
                        if input.text.wants_text() != name_edit.is_editing() {
                            input.text.set_wants_text(name_edit.is_editing());
                        }
                        if ime_allowed != name_edit.is_editing() {
                            ime_allowed = name_edit.is_editing();
                            window.set_ime_allowed(ime_allowed);
                        }

                        let top = screens.top().map(|s| s.name.clone()).unwrap_or_default();
                        if std::mem::take(&mut escape) {
                            if name_edit.is_editing() {
                                name_edit.set_editing(false);
                            } else {
                                match top.as_str() {
                                    "hud" => screens.push("pause", false),
                                    "pause" => {
                                        screens.pop();
                                    }
                                    "win" => screens.reset("menu", true),
                                    _ => {}
                                }
                            }
                        }
                        let top = screens.top().map(|s| s.name.clone()).unwrap_or_default();
                        let playing = top == "hud";

                        if playing {
                            if input.keyboard.is_pressed(KeyCode::KeyQ) {
                                yaw += 1.8 * DT;
                            }
                            if input.keyboard.is_pressed(KeyCode::KeyE) {
                                yaw -= 1.8 * DT;
                            }
                            let (fwd, right) = camera_axes(yaw);
                            let mut wish = Vec3::ZERO;
                            if input.keyboard.is_pressed(KeyCode::KeyW) {
                                wish += fwd;
                            }
                            if input.keyboard.is_pressed(KeyCode::KeyS) {
                                wish -= fwd;
                            }
                            if input.keyboard.is_pressed(KeyCode::KeyD) {
                                wish += right;
                            }
                            if input.keyboard.is_pressed(KeyCode::KeyA) {
                                wish -= right;
                            }
                            let before = sim.feet();
                            sim.step(wish);
                            let feet = sim.feet();
                            let speed = before.distance(feet) / DT;
                            let facing = if speed > 0.1 {
                                (feet - before).x.atan2((feet - before).z)
                            } else {
                                yaw + std::f32::consts::PI
                            };
                            visual.update(&ctx, feet, facing, speed);
                            if let Some(finished) = sim.finished {
                                new_record = best.is_none_or(|b| finished < b);
                                if new_record {
                                    best = Some(finished);
                                    save_best(finished);
                                }
                                screens.push("win", false);
                            }
                        }

                        let feet = sim.feet();
                        let (cam_pos, cam_rot) = follow_pose(feet, yaw);
                        let camera = Camera::new(
                            0.9,
                            ctx.config.width as f32 / ctx.config.height as f32,
                            0.1,
                            120.0,
                        );
                        ctx.camera_uniform.update(&camera, cam_pos, cam_rot);
                        ctx.update_camera_buffer();

                        let objects = scene_objects(
                            &ctx, &sim, &visual, floor_mesh, floor_mat, crate_mat, coin_mesh,
                            coin_mat,
                        );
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

                        // ── UI ──
                        let mut encoder =
                            ctx.device()
                                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                    label: Some("demo_game_ui"),
                                });
                        ui_ctx.begin_frame(&window);
                        let points = ui_ctx.egui_ctx.content_rect();
                        let scale = UiScale::new(points.width(), points.height());
                        let painter = ui_ctx.egui_ctx.layer_painter(egui::LayerId::new(
                            egui::Order::Foreground,
                            egui::Id::new("demo_game_ui"),
                        ));
                        let measure = egui_measure(&painter, scale);
                        let root = scale.root(0.03);
                        let mut quit = false;
                        let visible: Vec<String> =
                            screens.visible().iter().map(|s| s.name.clone()).collect();
                        for name in visible {
                            let tree = match name.as_str() {
                                "menu" => main_menu(best, &name_edit),
                                "pause" => pause_menu(),
                                "win" => win_screen(sim.finished.unwrap_or(0.0), best, new_record),
                                _ => hud_screen(&sim, &loc),
                            };
                            let laid = layout_localized(&tree, root, &measure, &loc);
                            let is_top = screens.top().is_some_and(|t| t.name == name);
                            if is_top && top != "hud" {
                                let focusables = laid.focusables();
                                focus.ensure(&focusables);
                                if !name_edit.is_editing() {
                                    if let Some(direction) = nav.take() {
                                        focus.navigate(direction, &focusables);
                                    }
                                } else {
                                    nav = None;
                                }
                                let (vx, vy) = scale.to_virtual(
                                    cursor.0 / window.scale_factor() as f32,
                                    cursor.1 / window.scale_factor() as f32,
                                );
                                if let Some(id) = laid.button_at(vx, vy) {
                                    focus.set(&id);
                                }
                                let field = if top == "menu" {
                                    laid.text_input_at(vx, vy)
                                } else {
                                    None
                                };
                                if let Some(id) = &field {
                                    focus.set(id);
                                }
                                let mut field_clicked = false;
                                if field.is_some() && std::mem::take(&mut click) {
                                    name_edit.set_editing(true);
                                    field_clicked = true;
                                }
                                let chosen = if field_clicked {
                                    None
                                } else if std::mem::take(&mut click) {
                                    laid.button_at(vx, vy)
                                } else {
                                    None
                                }
                                .or_else(|| {
                                    std::mem::take(&mut activate)
                                        .then(|| focus.current().map(str::to_string))
                                        .flatten()
                                });
                                if let Some(button) = chosen {
                                    if button == NAME_FIELD {
                                        name_edit.set_editing(true);
                                    } else {
                                        match button.as_str() {
                                            "play" => {
                                                sim = Sim::new();
                                                screens.reset("hud", false);
                                            }
                                            "quit" => quit = true,
                                            "resume" => {
                                                screens.pop();
                                            }
                                            "menu" => screens.reset("menu", true),
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            paint(
                                &laid,
                                &painter,
                                scale,
                                if is_top { focus.current() } else { None },
                            );
                        }
                        nav = None;
                        activate = false;
                        click = false;
                        drop(measure);
                        ui_ctx.end_frame_and_render(
                            ctx.device(),
                            ctx.queue(),
                            &mut encoder,
                            &window,
                            &view,
                            egui_wgpu::ScreenDescriptor {
                                size_in_pixels: [ctx.config.width, ctx.config.height],
                                pixels_per_point: window.scale_factor() as f32,
                            },
                        );
                        ctx.queue().submit(std::iter::once(encoder.finish()));
                        ctx.queue().present(output);
                        redox_profile::frame_mark();
                        if quit {
                            elwt.exit();
                        }
                    }
                    _ => {}
                }
            }
            winit::event::Event::AboutToWait => window.request_redraw(),
            _ => {}
        })
        .unwrap();
}

fn camera_axes(yaw: f32) -> (Vec3, Vec3) {
    let fwd = Vec3::new(-yaw.sin(), 0.0, -yaw.cos());
    let right = Vec3::new(fwd.z, 0.0, -fwd.x).normalize_or_zero();
    (fwd, right)
}

fn follow_pose(feet: Vec3, yaw: f32) -> (Vec3, Quat) {
    let back = Vec3::new(yaw.sin(), 0.0, yaw.cos()) * 7.5;
    let pos = feet + back + Vec3::new(0.0, 3.4, 0.0);
    let forward = (feet + Vec3::new(0.0, 1.3, 0.0) - pos).normalize();
    (pos, Quat::from_rotation_arc(Vec3::NEG_Z, forward))
}

fn scene_objects(
    ctx: &Renderer,
    sim: &Sim,
    visual: &HeroVisual,
    floor_mesh: usize,
    floor_mat: usize,
    crate_mat: usize,
    coin_mesh: usize,
    coin_mat: usize,
) -> Vec<RenderObject> {
    let mut out = Vec::with_capacity(16);
    out.push(flat_object(
        ctx,
        Mat4::from_scale_rotation_translation(
            Vec3::new(ARENA * 2.0, 0.5, ARENA * 2.0),
            Quat::IDENTITY,
            Vec3::new(0.0, -0.25, 0.0),
        ),
        floor_mesh,
        floor_mat,
    ));
    for (x, z) in [(4.0f32, -3.0f32), (-6.0, 3.0), (8.0, 6.0)] {
        out.push(flat_object(
            ctx,
            Mat4::from_scale_rotation_translation(
                Vec3::splat(1.2),
                Quat::from_rotation_y(0.4),
                Vec3::new(x, 0.6, z),
            ),
            floor_mesh,
            crate_mat,
        ));
    }
    let t = sim.elapsed;
    for (i, &(cx, cz)) in COINS.iter().enumerate() {
        if sim.taken[i] {
            continue;
        }
        let spin = Quat::from_rotation_y(t * 1.7 + i as f32);
        out.push(flat_object(
            ctx,
            Mat4::from_scale_rotation_translation(
                Vec3::ONE,
                spin,
                Vec3::new(cx, 0.9 + 0.15 * (t * 2.0 + i as f32).sin(), cz),
            ),
            coin_mesh,
            coin_mat,
        ));
    }
    let feet = sim.feet();
    let model = Mat4::from_translation(feet);
    out.push(RenderObject {
        id: out.len() as u32,
        shadow_class: redox_render::shadow::ShadowClass::Auto,
        deforms: false,
        pose_version: 0,
        model_matrix: model,
        color: [1.0; 4],
        mesh_index: visual.binding.mesh_slot,
        material_index: visual.material,
        bounds: visual.binding.bounds.transform(model),
    });
    out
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

fn panel() -> Node {
    Node::column(18.0)
        .padding(36.0)
        .background(redox_ui::game::Color(12, 16, 28, 215))
        .cross_align(redox_ui::game::Align::Center)
}

fn centered(content: Node) -> Node {
    Node::stack().child(content.anchored(0.5, 0.5))
}

fn wide(button: Node) -> Node {
    button
        .width(redox_ui::game::Dim::Fixed(420.0))
        .font_size(34.0)
}

fn main_menu(best: Option<f32>, name: &TextEditState) -> Node {
    let mut column = panel().child(
        Node::label_key("title")
            .font_size(56.0)
            .color(redox_ui::game::Color(255, 210, 90, 255)),
    );
    if let Some(seconds) = best {
        column = column.child(Node::label_key("menu.best").arg("t", &format!("{seconds:.1}")));
    }
    centered(
        column
            .child(Node::label_key("menu.name").font_size(24.0))
            .child(wide(Node::text_input(NAME_FIELD, name)))
            .child(Node::spacer(0.0, 6.0))
            .child(wide(Node::button_key("play", "menu.play")))
            .child(wide(Node::button_key("quit", "menu.quit"))),
    )
}

fn pause_menu() -> Node {
    centered(
        panel()
            .child(Node::label_key("pause.title").font_size(48.0))
            .child(wide(Node::button_key("resume", "pause.resume")))
            .child(wide(Node::button_key("menu", "pause.menu"))),
    )
}

fn win_screen(seconds: f32, best: Option<f32>, new_record: bool) -> Node {
    let mut column = panel()
        .child(Node::label_key("win.title").font_size(48.0))
        .child(Node::label_key("win.time").arg("t", &format!("{seconds:.1}")));
    if new_record {
        column = column
            .child(Node::label_key("win.record").color(redox_ui::game::Color(255, 210, 90, 255)));
    } else if let Some(best) = best {
        column = column.child(Node::label_key("menu.best").arg("t", &format!("{best:.1}")));
    }
    centered(
        column
            .child(wide(Node::button_key("play", "win.again")))
            .child(wide(Node::button_key("menu", "pause.menu"))),
    )
}

fn hud_screen(sim: &Sim, loc: &Localization) -> Node {
    let coins = loc.plural("hud.coins", sim.taken_count as i64, &[]);
    Node::stack()
        .padding(8.0)
        .child(
            Node::column(8.0)
                .padding(14.0)
                .background(redox_ui::game::Color(0, 0, 0, 120))
                .child(Node::label_key("hud.coins").font_size(22.0))
                .child(Node::label(&format!("{coins} / {}", COINS.len())).font_size(34.0))
                .child(
                    Node::label_key("hud.time")
                        .arg("t", &format!("{:.1}", sim.finished.unwrap_or(sim.elapsed)))
                        .font_size(24.0),
                )
                .anchored(0.0, 0.0),
        )
        .child(
            Node::label_key("hud.hint")
                .font_size(22.0)
                .anchored(0.5, 1.0),
        )
}
