//! rollout_game: an endless roller — a ball sprints down an endless three-lane
//! track, you steer (A/D, arrows or mouse), jump low barriers (Space), dodge
//! tall ones, ride boost pads, grab the magnet and hoover up coins. Speed
//! ramps with distance; one crash ends the run. Built on the game stack:
//! deterministic Sim core (shared with the headless `--selftest`), procedural
//! chunk generation, particle bursts, game-UI screens with RU/EN localization
//! and an IME name field, persistent best distance between runs, and vendored
//! Kenney CC0 low-poly nature models (see `assets/lowpoly/`).
//!
//! Run:       cargo run -p rollout_game --release
//! Self-test: cargo run -p rollout_game --release -- --selftest
//! Bench:     cargo run -p rollout_game --release -- --bench [--frames N] [--size WxH]
//!            (offscreen render loop with an autopilot driver; prints
//!            avg/p50/p95 frame times — the "how fast is a real game" probe)
//! Shots:     cargo run -p rollout_game --release -- --shot [--frames N] [--size WxH]
//!            (offscreen PNGs to /tmp/gigatool/rollout_shots for visual QA)

#![allow(clippy::unwrap_used)]

#[path = "../../redox_core/examples/common/renderdoc.rs"]
mod renderdoc;

use std::collections::BTreeMap;
use std::time::Instant;

use redox_core::config::EngineConfig;
use redox_core::window::RunClosure;
use redox_core::window::create_window;
use redox_ecs::World;
use redox_input::InputState;
use redox_math::{Mat4, Quat, Vec3};
use redox_render::camera::Camera;
use redox_render::context::RenderContext;
use redox_render::frame::FrameView;
use redox_render::light::{DirectionalLight, LightScene};
use redox_render::material::Material;
use redox_render::mesh::primitive;
use redox_render::{RenderObject, Renderer};
use redox_ui::UiContext;
use redox_ui::game::paint::{egui_measure, paint};
use redox_ui::game::{
    Direction, Focus, Localization, Node, ScreenStack, TextEditState, UiScale, layout_localized,
};
use winit::event::{ElementState, MouseButton};
use winit::keyboard::{KeyCode, PhysicalKey};

// ---------------------------------------------------------------------------
// Simulation core (pure, deterministic — shared by window, selftest, bench)
// ---------------------------------------------------------------------------


mod scene;
mod sim;
mod ui;
mod meta;

use scene::*;
use sim::*;
use ui::*;
use meta::{load_profile, save_profile};

// Entry point + windowed game
// ---------------------------------------------------------------------------

fn main() {
    env_logger::init();
    redox_profile::init();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        std::process::exit(if selftest() { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--shot") {
        std::process::exit(if shot(&args) { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--bench") {
        std::process::exit(if bench(&args) { 0 } else { 1 });
    }
    windowed();
}

fn trail_mat(mats: &Mats, trail: u8) -> usize {
    match trail {
        1 => mats.boost,
        2 => mats.magnet,
        _ => mats.spark,
    }
}

fn windowed() {
    let config = EngineConfig {
        window_title: "RedOx — demo_roll".to_string(),
        ..Default::default()
    };
    let (event_loop, window) = create_window(&config);
    let mut ctx = pollster::block_on(RenderContext::new(
        window.clone(),
        config.wgpu_present_mode(),
    ));
    ctx.set_render_scale(config.render_scale);
    ctx.set_aa_sharp(config.aa_sharp);
    configure_renderer(&mut ctx);
    let mut ui_ctx = UiContext::new(&window, ctx.device(), ctx.surface_format());

    let meshes = make_meshes(&mut ctx);
    let mats = make_materials(&mut ctx);
    let lights = light_scene();

    let mut loc = localization();
    let mut screens = ScreenStack::default();
    screens.reset("menu", true);
    let mut focus = Focus::default();
    focus.set("play");
    let mut name_edit = TextEditState::new("");
    let mut ime_allowed = false;
    let mut best = load_best();
    let mut new_record = false;
    let mut over_shown = false;
    let mut crash_timer = 0.0f32;
    let mut profile = load_profile();

    let mut sim = Sim::with_config(profile.sim_config());
    let mut particles = Particles::default();

    let mut input = InputState::new();
    let renderdoc = renderdoc::try_load();
    let mut capture_next = false;
    let mut cursor = (0.0f32, 0.0f32);
    let mut click = false;
    let mut activate = false;
    let mut nav: Option<Direction> = None;
    let mut escape = false;
    let mut last = Instant::now();
    let mut fps_frames: u32 = 0;
    let mut fps_time: f32 = 0.0;
    let mut fps_worst: f32 = 0.0;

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
                                        KeyCode::Enter
                                        | KeyCode::NumpadEnter
                                        | KeyCode::Escape => {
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
                                KeyCode::ArrowDown | KeyCode::KeyS => {
                                    nav = Some(Direction::Down)
                                }
                                KeyCode::ArrowUp | KeyCode::KeyW => nav = Some(Direction::Up),
                                KeyCode::ArrowLeft | KeyCode::KeyA => {
                                    nav = Some(Direction::Left)
                                }
                                KeyCode::ArrowRight | KeyCode::KeyD => {
                                    nav = Some(Direction::Right)
                                }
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
                        let dt = last.elapsed().as_secs_f32().min(0.05);
                        last = Instant::now();
                        if std::mem::take(&mut capture_next) {
                            match &renderdoc {
                                Some(doc) => renderdoc::trigger_capture(doc),
                                None => log::warn!("renderdoc: F9 pressed but library not loaded"),
                            }
                        }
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
                                    "shop" => {
                                        screens.pop();
                                    }
                                    "over" => screens.reset("menu", true),
                                    _ => {}
                                }
                            }
                        }
                        let top = screens.top().map(|s| s.name.clone()).unwrap_or_default();
                        let playing = top == "hud";
                        fps_frames += 1;
                        fps_time += dt;
                        fps_worst = fps_worst.max(dt);
                        if fps_time >= 2.0 {
                            eprintln!(
                                "fps {:.1} (frame avg {:.2}ms worst {:.1}ms) screen={top} dist={:.0}",
                                fps_frames as f32 / fps_time,
                                fps_time * 1000.0 / fps_frames.max(1) as f32,
                                fps_worst * 1000.0,
                                sim.distance()
                            );
                            fps_frames = 0;
                            fps_time = 0.0;
                            fps_worst = 0.0;
                        }

                        if playing {
                            let key_steer = (input.keyboard.is_pressed(KeyCode::KeyD)
                                || input.keyboard.is_pressed(KeyCode::ArrowRight)) as i32
                                - (input.keyboard.is_pressed(KeyCode::KeyA)
                                    || input.keyboard.is_pressed(KeyCode::ArrowLeft))
                                    as i32;
                            let width = window.inner_size().width.max(1) as f32;
                            let mouse_steer =
                                ((cursor.0 / window.scale_factor() as f32) / width - 0.5) * 2.0;
                            let steer = if key_steer != 0 {
                                key_steer as f32
                            } else {
                                mouse_steer.clamp(-1.0, 1.0)
                            };
                            let jump = input.keyboard.was_pressed(KeyCode::Space)
                                || input.keyboard.was_pressed(KeyCode::KeyW)
                                || input.keyboard.was_pressed(KeyCode::ArrowUp);
                            sim.step(dt, steer, jump);
                            for event in sim.take_events() {
                                match event {
                                    SimEvent::Coin(at) => {
                                        particles.burst(at, 8, mats.spark, 3.0)
                                    }
                                    SimEvent::Crash(at) => {
                                        particles.burst(at, 26, mats.ember, 6.0)
                                    }
                                    SimEvent::Boost(at) => {
                                        particles.burst(at, 16, mats.boost, 5.0)
                                    }
                                    SimEvent::Magnet(at) => {
                                        particles.burst(at, 14, mats.magnet, 3.5)
                                    }
                                    SimEvent::NearMiss(at) => {
                                        particles.burst(at, 6, mats.spark, 2.0)
                                    }
                                }
                            }
                            if sim.crashed {
                                crash_timer += dt;
                                if crash_timer > 0.8 && !over_shown {
                                    over_shown = true;
                                    let dist = sim.distance();
                                    new_record =
                                        best.is_none_or(|(b, _)| dist > b);
                                    if new_record {
                                        best = Some((dist, sim.coins));
                                        save_best(dist, sim.coins);
                                    }
                                    profile.apply_run(
                                        sim.coins,
                                        sim.near_misses,
                                        sim.boosts,
                                        dist,
                                    );
                                    save_profile(&profile);
                                    screens.push("over", false);
                                }
                            }
                        }
                        if playing && sim.grounded && sim.speed > 9.0 {
                            let at = sim.pos + Vec3::new(0.0, -0.35, 0.45);
                            particles.burst(at, 1, trail_mat(&mats, profile.trail), 0.7);
                        }
                        particles.update(if playing { dt } else { 0.0 });

                        let cam_pos = Vec3::new(
                            sim.pos.x * 0.55,
                            3.1 + sim.pos.y * 0.22,
                            sim.pos.z + 7.0,
                        );
                        let target = Vec3::new(sim.pos.x * 0.8, 1.1, sim.pos.z - 6.0);
                        let forward = (target - cam_pos).normalize();
                        let cam_rot = Quat::from_rotation_arc(Vec3::NEG_Z, forward);
                        let speed_k = (sim.speed - START_SPEED) / (MAX_SPEED - START_SPEED);
                        let fov = 0.95 + speed_k.clamp(0.0, 1.0) * 0.16;
                        let camera = Camera::new(
                            fov,
                            ctx.config.width as f32 / ctx.config.height as f32,
                            0.1,
                            240.0,
                        );
                        ctx.camera_uniform.update(&camera, cam_pos, cam_rot);
                        ctx.update_camera_buffer();

                        let objects =
                            scene_objects(&ctx, &sim, &particles, &meshes, &mats, sim.time, profile.skin as usize);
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
                                    label: Some("demo_roll_ui"),
                                });
                        ui_ctx.begin_frame(&window);
                        let points = ui_ctx.egui_ctx.content_rect();
                        let scale = UiScale::new(points.width(), points.height());
                        let painter = ui_ctx.egui_ctx.layer_painter(egui::LayerId::new(
                            egui::Order::Foreground,
                            egui::Id::new("demo_roll_ui"),
                        ));
                        let measure = egui_measure(&painter, scale);
                        let root = scale.root(0.03);
                        let mut quit = false;
                        let visible: Vec<String> =
                            screens.visible().iter().map(|s| s.name.clone()).collect();
                        for name in visible {
                            let tree = match name.as_str() {
                                "menu" => main_menu(best, &name_edit),
                                "shop" => shop_screen(&profile, &loc),
                                "pause" => pause_menu(),
                                "over" => over_screen(&sim, best, new_record),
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
                                        let mut handled = false;
                                        if let Some(rest) = button.strip_prefix("skin") {
                                            if let Ok(i) = rest.parse::<usize>() {
                                                handled = profile.tap_skin(i);
                                            }
                                        } else if let Some(rest) =
                                            button.strip_prefix("trail")
                                        {
                                            if let Ok(i) = rest.parse::<usize>() {
                                                handled = profile.tap_trail(i);
                                            }
                                        } else if let Some(rest) =
                                            button.strip_prefix("up")
                                        {
                                            if let Ok(i) = rest.parse::<usize>() {
                                                handled = profile.tap_upgrade(i);
                                            }
                                        }
                                        if handled {
                                            save_profile(&profile);
                                        } else if button == "shop" {
                                            screens.push("shop", false);
                                        } else {
                                            match button.as_str() {
                                            "play" => {
                                                sim = Sim::with_config(profile.sim_config());
                                                particles.items.clear();
                                                over_shown = false;
                                                crash_timer = 0.0;
                                                new_record = false;
                                                screens.reset("hud", false);
                                            }
                                            "lang" => {
                                                let next =
                                                    if loc.language() == "ru" { "en" } else { "ru" };
                                                loc.set_language(next);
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

// ---------------------------------------------------------------------------
// Offscreen screenshots (autopilot-driven, for headless visual QA)
// ---------------------------------------------------------------------------

fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    w: u32,
    h: u32,
) -> Vec<u8> {
    let bytes_per_row = w * 4;
    assert_eq!(
        bytes_per_row % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT,
        0,
        "width must keep rows 256-byte aligned"
    );
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rollout_screenshot_readback"),
        size: u64::from(bytes_per_row * h),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(std::iter::once(encoder.finish()));
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().expect("readback channel").expect("map buffer");
    let data = slice.get_mapped_range().expect("mapped range").to_vec();
    buffer.unmap();
    data
}

fn shot(args: &[String]) -> bool {
    let frames: usize = args
        .iter()
        .position(|a| a == "--frames")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(480);
    let (bw, bh): (u32, u32) = args
        .iter()
        .position(|a| a == "--size")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| {
            let (a, b) = v.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or((1280, 720));
    let out_dir = std::path::PathBuf::from("/tmp/gigatool/rollout_shots");
    std::fs::create_dir_all(&out_dir).expect("create shot dir");

    let mut instance_desc = wgpu::InstanceDescriptor::new_without_display_handle();
    instance_desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(instance_desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .expect("no GPU adapter");
    let wanted = wgpu::Features::PRIMITIVE_INDEX
        | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
        | wgpu::Features::TEXTURE_COMPRESSION_BC
        | wgpu::Features::MULTI_DRAW_INDIRECT_COUNT
        | redox_render::PROFILER_FEATURES;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("rollout_shot"),
        required_features: adapter.features() & wanted,
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    }))
    .expect("device");
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: bw,
        height: bh,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
        color_space: Default::default(),
    };
    let mut renderer = Renderer::from_shared_device(device, queue, &adapter, None, config);
    renderer.set_aa_sharp(true);
    configure_renderer(&mut renderer);
    let meshes = make_meshes(&mut renderer);
    let mats = make_materials(&mut renderer);
    let lights = light_scene();
    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rollout_shot_target"),
        size: wgpu::Extent3d {
            width: bw,
            height: bh,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());

    let mut sim = Sim::new();
    let mut pilot = Autopilot::new();
    let mut particles = Particles::default();
    let dt = 1.0 / 60.0;
    for frame in 0..frames {
        if sim.crashed {
            sim = Sim::new();
            particles.items.clear();
        }
        let (steer, jump) = pilot.decide(&sim);
        sim.step(dt, steer, jump);
        for event in sim.take_events() {
            match event {
                SimEvent::Coin(at) => particles.burst(at, 8, mats.spark, 3.0),
                SimEvent::Crash(at) => particles.burst(at, 26, mats.ember, 6.0),
                SimEvent::Boost(at) => particles.burst(at, 16, mats.boost, 5.0),
                SimEvent::Magnet(at) => particles.burst(at, 14, mats.magnet, 3.5),
                SimEvent::NearMiss(at) => particles.burst(at, 6, mats.spark, 2.0),
            }
        }
        if sim.grounded && sim.speed > 9.0 {
            particles.burst(
                sim.pos + Vec3::new(0.0, -0.35, 0.45),
                1,
                mats.spark,
                0.7,
            );
        }
        particles.update(dt);
        let cam_pos = Vec3::new(sim.pos.x * 0.55, 3.1 + sim.pos.y * 0.22, sim.pos.z + 7.0);
        let target_p = Vec3::new(sim.pos.x * 0.8, 1.1, sim.pos.z - 6.0);
        let forward = (target_p - cam_pos).normalize();
        let cam_rot = Quat::from_rotation_arc(Vec3::NEG_Z, forward);
        let speed_k = (sim.speed - START_SPEED) / (MAX_SPEED - START_SPEED);
        let fov = 0.95 + speed_k.clamp(0.0, 1.0) * 0.16;
        let camera = Camera::new(fov, bw as f32 / bh as f32, 0.1, 240.0);
        renderer.camera_uniform.update(&camera, cam_pos, cam_rot);
        renderer.update_camera_buffer();
        let objects = scene_objects(&renderer, &sim, &particles, &meshes, &mats, sim.time, 0);
        let fv = FrameView::new(&camera, &objects, &lights);
        renderer.render_frame_view(&fv, &view).expect("shot render");
        let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
        if (frame + 1) % 120 == 0 {
            let pixels = read_texture(&renderer.device, &renderer.queue, &target, bw, bh);
            let path = out_dir.join(format!("shot_{:04}.png", frame + 1));
            image::save_buffer(&path, &pixels, bw, bh, image::ColorType::Rgba8)
                .expect("write png");
            println!(
                "wrote {} (dist {:.0}m coins {} near {} objects {})",
                path.display(),
                sim.distance(),
                sim.coins,
                sim.near_misses,
                objects.len()
            );
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Headless benchmark (offscreen, autopilot): the "how fast is a real game"
// probe used before launching the window.
// ---------------------------------------------------------------------------

fn bench(args: &[String]) -> bool {
    let frames: usize = args
        .iter()
        .position(|a| a == "--frames")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(600);
    let (bw, bh): (u32, u32) = args
        .iter()
        .position(|a| a == "--size")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| {
            let (a, b) = v.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or((1920, 1080));

    let mut instance_desc = wgpu::InstanceDescriptor::new_without_display_handle();
    instance_desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(instance_desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .expect("no GPU adapter");
    println!("bench adapter: {}", adapter.get_info().name);
    let wanted = wgpu::Features::PRIMITIVE_INDEX
        | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
        | wgpu::Features::TEXTURE_COMPRESSION_BC
        | wgpu::Features::MULTI_DRAW_INDIRECT_COUNT
        | redox_render::PROFILER_FEATURES;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("demo_roll_bench"),
        required_features: adapter.features() & wanted,
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    }))
    .expect("device");

    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: bw,
        height: bh,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
        color_space: Default::default(),
    };
    let mut renderer = Renderer::from_shared_device(device, queue, &adapter, None, config);
    renderer.set_aa_sharp(true);
    configure_renderer(&mut renderer);
    let meshes = make_meshes(&mut renderer);
    let mats = make_materials(&mut renderer);
    let lights = light_scene();

    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("demo_roll_bench_target"),
        size: wgpu::Extent3d {
            width: bw,
            height: bh,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());

    let mut sim = Sim::new();
    let mut pilot = Autopilot::new();
    let mut particles = Particles::default();
    let mut times_ms: Vec<f32> = Vec::with_capacity(frames);
    let dt = 1.0 / 60.0;
    for _ in 0..frames {
        let frame_start = Instant::now();
        if sim.crashed {
            sim = Sim::new();
            particles.items.clear();
        }
        let (steer, jump) = pilot.decide(&sim);
        sim.step(dt, steer, jump);
        for event in sim.take_events() {
            match event {
                SimEvent::Coin(at) => particles.burst(at, 8, mats.spark, 3.0),
                SimEvent::Crash(at) => particles.burst(at, 26, mats.ember, 6.0),
                SimEvent::Boost(at) => particles.burst(at, 16, mats.boost, 5.0),
                SimEvent::Magnet(at) => particles.burst(at, 14, mats.magnet, 3.5),
                SimEvent::NearMiss(at) => particles.burst(at, 6, mats.spark, 2.0),
            }
        }
        if sim.grounded && sim.speed > 9.0 {
            particles.burst(
                sim.pos + Vec3::new(0.0, -0.35, 0.45),
                1,
                mats.spark,
                0.7,
            );
        }
        particles.update(dt);

        let cam_pos = Vec3::new(sim.pos.x * 0.55, 3.1 + sim.pos.y * 0.22, sim.pos.z + 7.0);
        let target_p = Vec3::new(sim.pos.x * 0.8, 1.1, sim.pos.z - 6.0);
        let forward = (target_p - cam_pos).normalize();
        let cam_rot = Quat::from_rotation_arc(Vec3::NEG_Z, forward);
        let speed_k = (sim.speed - START_SPEED) / (MAX_SPEED - START_SPEED);
        let fov = 0.95 + speed_k.clamp(0.0, 1.0) * 0.16;
        let camera = Camera::new(fov, bw as f32 / bh as f32, 0.1, 240.0);
        renderer.camera_uniform.update(&camera, cam_pos, cam_rot);
        renderer.update_camera_buffer();
        let objects = scene_objects(&renderer, &sim, &particles, &meshes, &mats, sim.time, 0);
        let fv = FrameView::new(&camera, &objects, &lights);
        renderer.render_frame_view(&fv, &view).expect("bench render");
        let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
        times_ms.push(frame_start.elapsed().as_secs_f32() * 1000.0);
    }

    times_ms.sort_by(|a, b| a.total_cmp(b));
    let n = times_ms.len();
    let avg = times_ms.iter().sum::<f32>() / n as f32;
    let p50 = times_ms[n / 2];
    let p95 = times_ms[(n as f32 * 0.95) as usize].min(times_ms[n - 1]);
    println!(
        "bench {}x{} frames={} avg={avg:.2}ms p50={p50:.2}ms p95={p95:.2}ms fps={:.1} distance={:.0}m coins={} crashed={} objects~{}",
        bw,
        bh,
        n,
        1000.0 / avg,
        sim.distance(),
        sim.coins,
        sim.crashed,
        scene_objects(&renderer, &sim, &particles, &meshes, &mats, sim.time, 0).len()
    );
    println!("gpu: {}", renderer.gpu_profiler.report());
    true
}
