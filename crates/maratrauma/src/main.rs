//! Maratrauma: cooperative 3D first-person submarine crew simulator.
//! Deterministic Sim core (`sim.rs` + crew bots in `bots.rs`), FPS windowed
//! loop with station panels (`ui.rs`), procedural scene (`scene.rs`).
//!
//! Run:       cargo run -p maratrama --release
//! Self-test: cargo run -p maratrama --release -- --selftest
//! Bench:     cargo run -p maratrama --release -- --bench [--frames N] [--size WxH]
//! Shots:     cargo run -p maratrama --release -- --shot [--frames N] [--size WxH]

#![allow(clippy::unwrap_used)]

#[path = "../../redox_core/examples/common/renderdoc.rs"]
mod renderdoc;

mod bots;
mod meta;
mod scene;
mod sim;
mod ui;

use std::time::Instant;

use redox_core::config::EngineConfig;
use redox_core::window::RunClosure;
use redox_core::window::create_window;
use redox_input::InputState;
use redox_math::{Quat, Vec3};
use redox_render::camera::Camera;
use redox_render::context::RenderContext;
use redox_render::frame::FrameView;
use redox_render::{Renderer, RenderObject};
use redox_ui::UiContext;
use redox_ui::game::paint::{egui_measure, paint};
use redox_ui::game::{Focus, ScreenStack, UiScale, layout_localized};
use winit::event::{DeviceEvent, ElementState, MouseButton};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::CursorGrabMode;

use scene::*;
use sim::*;
use meta::{load_meta, save_meta};
use ui::*;

fn main() {
    env_logger::init();
    redox_profile::init();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        std::process::exit(if meta::selftest() { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--bench") {
        std::process::exit(if bench(&args) { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--shot") {
        std::process::exit(if shot(&args) { 0 } else { 1 });
    }
    windowed();
}

fn fwd_from_yaw_pitch(yaw: f32, pitch: f32) -> Vec3 {
    Vec3::new(pitch.cos() * yaw.cos(), pitch.sin(), pitch.cos() * yaw.sin())
}

fn burst_for_event(
    particles: &mut Particles,
    mats: &Mats,
    sim: &Sim,
    event: SimEvent,
) {
    match event {
        SimEvent::Breach(comp) => {
            let at = Vec3::new(comp_center(comp), 1.4, 3.2);
            particles.burst(at, 10, mats.water, 2.5);
        }
        SimEvent::Fire(comp) => {
            let at = Vec3::new(comp_center(comp), 1.2, 0.0);
            particles.burst(at, 10, mats.fire, 2.0);
        }
        SimEvent::Ram => {
            particles.burst(Vec3::new(18.0, 1.5, 0.0), 22, mats.fire, 5.0);
        }
        SimEvent::CreatureDeath(pos) => {
            particles.burst(pos, 14, mats.mineral, 3.0);
        }
        SimEvent::Mine(pos) => {
            particles.burst(pos, 8, mats.mineral, 2.0);
        }
        SimEvent::CraftDone(_) => {
            let at = sim.device_pos(sim.device(DeviceKind::Fabricator));
            particles.burst(at, 10, mats.screen_cyan, 2.0);
        }
        SimEvent::Death(_) | SimEvent::MissionAdvance(_) | SimEvent::Victory | SimEvent::Defeat => {}
    }
}

fn windowed() {
    let config = EngineConfig {
        window_title: "RedOx — Маратраума".to_string(),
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

    let mut loc = localization();
    let mut screens = ScreenStack::default();
    screens.reset("menu", true);
    let mut focus = Focus::default();
    focus.set("play");
    let mut meta = load_meta();
    let mut meta_applied = false;

    let mut sim = Sim::new();
    let mut particles = Particles::default();
    let mut yaw: f32 = 0.0;
    let mut pitch: f32 = 0.0;
    let mut panel: Option<DeviceKind> = None;
    let mut mouse_down = false;
    let mut grabbed = false;
    let mut last_shot = -1.0f32;

    let mut input = InputState::new();
    let renderdoc = renderdoc::try_load();
    let mut capture_next = false;
    let mut cursor = (0.0f32, 0.0f32);
    let mut click = false;
    let mut activate = false;
    let mut escape = false;
    let mut last = Instant::now();
    let mut fps_frames: u32 = 0;
    let mut fps_time: f32 = 0.0;
    let mut fps_worst: f32 = 0.0;

    event_loop
        .run_closure(move |event, elwt| match event {
            winit::event::Event::NewEvents(_) => input.begin_frame(),
            winit::event::Event::DeviceEvent {
                event: DeviceEvent::MouseMotion { delta },
                ..
            } => {
                if grabbed {
                    yaw += delta.0 as f32 * 0.0022;
                    pitch = (pitch - delta.1 as f32 * 0.0022).clamp(-1.45, 1.45);
                }
            }
            winit::event::Event::WindowEvent { event, .. } => {
                let consumed = ui_ctx.handle_window_event(&window, &event);
                input.process_window_event(&event);
                match &event {
                    winit::event::WindowEvent::KeyboardInput { event: key, .. }
                        if key.state == ElementState::Pressed && !key.repeat =>
                    {
                        match key.physical_key {
                            PhysicalKey::Code(KeyCode::F9) => capture_next = true,
                            PhysicalKey::Code(KeyCode::Escape) => escape = true,
                            PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter) => {
                                activate = true;
                            }
                            _ => {}
                        }
                    }
                    winit::event::WindowEvent::CursorMoved { position, .. } if !consumed => {
                        cursor = (position.x as f32, position.y as f32);
                    }
                    winit::event::WindowEvent::MouseInput {
                        state,
                        button: MouseButton::Left,
                        ..
                    } => {
                        mouse_down = *state == ElementState::Pressed;
                        if mouse_down {
                            click = true;
                        }
                    }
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
                        let top = screens
                            .top()
                            .map(|s| s.name.clone())
                            .unwrap_or_default();

                        if std::mem::take(&mut escape) {
                            if panel.is_some() {
                                panel = None;
                            } else {
                                match top.as_str() {
                                    "hud" => { screens.push("pause", false); }
                                    "pause" => {
                                        screens.pop();
                                    }
                                    "over" | "win" => {
                                        screens.reset("menu", true);
                                    }
                                    "how" => {
                                        screens.pop();
                                    }
                                    _ => {}
                                }
                            }
                        }
                        let top = screens
                            .top()
                            .map(|s| s.name.clone())
                            .unwrap_or_default();
                        let playing = top == "hud" && !sim.over;

                        // --- simulation step ---
                        if top != "pause" {
                            let mut frame = InputFrame::default();
                            if playing {
                                let fwd2 = Vec3::new(yaw.cos(), 0.0, yaw.sin());
                                let right2 = Vec3::new(-yaw.sin(), 0.0, yaw.cos());
                                let mut wish = Vec3::ZERO;
                                if input.keyboard.is_pressed(KeyCode::KeyW) {
                                    wish += fwd2;
                                }
                                if input.keyboard.is_pressed(KeyCode::KeyS) {
                                    wish -= fwd2;
                                }
                                if input.keyboard.is_pressed(KeyCode::KeyD) {
                                    wish += right2;
                                }
                                if input.keyboard.is_pressed(KeyCode::KeyA) {
                                    wish -= right2;
                                }
                                if sim.crew[sim.player_id].outside {
                                    let fwd3 = fwd_from_yaw_pitch(yaw, pitch);
                                    let mut wish3 = fwd3
                                        * (input.keyboard.is_pressed(KeyCode::KeyW) as i32
                                            - input.keyboard.is_pressed(KeyCode::KeyS) as i32)
                                            as f32
                                        + right2
                                            * (input.keyboard.is_pressed(KeyCode::KeyD) as i32
                                                - input.keyboard.is_pressed(KeyCode::KeyA) as i32)
                                                as f32;
                                    if input.keyboard.is_pressed(KeyCode::Space) {
                                        wish3 += Vec3::Y;
                                    }
                                    if input.keyboard.is_pressed(KeyCode::ControlLeft)
                                        || input.keyboard.is_pressed(KeyCode::KeyC)
                                    {
                                        wish3 -= Vec3::Y;
                                    }
                                    wish = wish3;
                                }
                                frame.move_dir = wish;
                                frame.sprint = input.keyboard.is_pressed(KeyCode::ShiftLeft)
                                    || input.keyboard.is_pressed(KeyCode::ShiftRight);
                                frame.switch = input.keyboard.was_pressed(KeyCode::Tab);
                                if input.keyboard.is_pressed(KeyCode::KeyE) {
                                    let it = sim.nearest_interaction(
                                        sim.player_id,
                                        fwd_from_yaw_pitch(yaw, pitch),
                                    );
                                    frame.hold = match it {
                                        Interact::Breach(_) => HoldAction::Patch,
                                        Interact::Fire(_) => HoldAction::Extinguish,
                                        Interact::Device(_) => HoldAction::Repair,
                                        Interact::Crew(_) => HoldAction::Treat,
                                        Interact::Node(_) => HoldAction::Mine,
                                        _ => HoldAction::None,
                                    };
                                }
                                if mouse_down
                                    && sim.stores.ammo > 0
                                    && sim.time - last_shot >= 0.12
                                {
                                    last_shot = sim.time;
                                    let eye = sim.crew[sim.player_id].eye_pos();
                                    let dir = fwd_from_yaw_pitch(yaw, pitch);
                                    sim.player_fire(eye, dir);
                                    particles.burst(
                                        eye + dir * 0.9,
                                        2,
                                        mats.muzzle,
                                        1.2,
                                    );
                                }
                                if input.keyboard.was_pressed(KeyCode::KeyE) {
                                    let it = sim.nearest_interaction(
                                        sim.player_id,
                                        fwd_from_yaw_pitch(yaw, pitch),
                                    );
                                    match it {
                                        Interact::Station(kind) => {
                                            panel = if panel == Some(kind) {
                                                None
                                            } else {
                                                Some(kind)
                                            };
                                        }
                                        Interact::Door(d) => sim.toggle_door(d),
                                        Interact::Airlock => {
                                            let p = sim.player_id;
                                            sim.toggle_airlock(p);
                                        }
                                        _ => {
                                            if panel.is_some() {
                                                panel = None;
                                            }
                                        }
                                    }
                                }
                            }
                            sim.step(dt, Some(&frame));
                            for event in sim.take_events() {
                                burst_for_event(&mut particles, &mats, &sim, event);
                            }
                            particles.update(dt);
                            if sim.over && !meta_applied {
                                meta_applied = true;
                                meta.apply_run(&sim);
                                save_meta(&meta);
                                screens.push(if sim.won { "win" } else { "over" }, false);
                            }
                        }

                        // --- camera ---
                        let crew = &sim.crew[sim.player_id];
                        let mut eye = crew.eye_pos();
                        let moving = input.keyboard.is_pressed(KeyCode::KeyW)
                            || input.keyboard.is_pressed(KeyCode::KeyA)
                            || input.keyboard.is_pressed(KeyCode::KeyS)
                            || input.keyboard.is_pressed(KeyCode::KeyD);
                        if playing && moving && !crew.outside {
                            eye.y += (sim.time * 9.0).sin() * 0.035;
                        }
                        if sim.shake > 0.0 {
                            eye += Vec3::new(
                                (sim.time * 71.0).sin(),
                                (sim.time * 67.0).cos(),
                                (sim.time * 73.0).sin(),
                            ) * sim.shake
                                * 0.05;
                        }
                        let fwd3 = fwd_from_yaw_pitch(yaw, pitch);
                        let cam_rot = Quat::from_rotation_arc(Vec3::NEG_Z, fwd3.normalize());
                        let camera = Camera::new(
                            1.05,
                            ctx.config.width as f32 / ctx.config.height as f32,
                            0.1,
                            240.0,
                        );
                        ctx.camera_uniform.update(&camera, eye, cam_rot);
                        ctx.update_camera_buffer();

                        // cursor grab while playing without an open panel
                        let want_grab = playing && panel.is_none();
                        if want_grab != grabbed {
                            grabbed = want_grab;
                            let mode = if want_grab {
                                CursorGrabMode::Confined
                            } else {
                                CursorGrabMode::None
                            };
                            let _ = window.set_cursor_grab(mode);
                        }

                        let lights = make_lights(&sim, eye);
                        let objects = scene_objects(
                            &ctx,
                            &sim,
                            &particles,
                            &meshes,
                            &mats,
                            playing || top == "pause",
                            if playing { Some((yaw, pitch)) } else { None },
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

                        // --- useful prompt for the HUD ---
                        let prompt = if playing {
                            let it = sim.nearest_interaction(sim.player_id, fwd3);
                            let key = match it {
                                Interact::Breach(_) => "pr.breach",
                                Interact::Fire(_) => "pr.fire",
                                Interact::Device(_) => "pr.repair",
                                Interact::Crew(_) => "pr.treat",
                                Interact::Node(_) => "pr.mine",
                                Interact::Station(_) => "pr.station",
                                Interact::Door(_) => "pr.door",
                                Interact::Airlock => {
                                    if sim.crew[sim.player_id].outside {
                                        "pr.airlock_in"
                                    } else {
                                        "pr.airlock"
                                    }
                                }
                                Interact::None => "",
                            };
                            if key.is_empty() {
                                String::new()
                            } else {
                                loc.format(key, &[])
                            }
                        } else {
                            String::new()
                        };

                        // --- UI ---
                        let mut encoder =
                            ctx.device()
                                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                    label: Some("maratrauma_ui"),
                                });
                        ui_ctx.begin_frame(&window);
                        let points = ui_ctx.egui_ctx.content_rect();
                        let scale = UiScale::new(points.width(), points.height());
                        let painter = ui_ctx.egui_ctx.layer_painter(egui::LayerId::new(
                            egui::Order::Foreground,
                            egui::Id::new("maratrauma_ui"),
                        ));
                        let measure = egui_measure(&painter, scale);
                        let root = scale.root(0.03);
                        let mut quit = false;
                        let visible: Vec<String> =
                            screens.visible().iter().map(|s| s.name.clone()).collect();
                        for name in visible {
                            let tree = match name.as_str() {
                                "menu" => main_menu(&meta),
                                "how" => how_screen(),
                                "pause" => pause_menu(),
                                "over" => over_screen(&sim, false),
                                "win" => over_screen(&sim, true),
                                _ => hud_screen(&sim, &loc, &prompt, panel),
                            };
                            let laid = layout_localized(&tree, root, &measure, &loc);
                            let is_top = screens.top().is_some_and(|t| t.name == name);
                            if is_top && (top != "hud" || panel.is_some()) {
                                let focusables = laid.focusables();
                                focus.ensure(&focusables);
                                let (vx, vy) = scale.to_virtual(
                                    cursor.0 / window.scale_factor() as f32,
                                    cursor.1 / window.scale_factor() as f32,
                                );
                                if let Some(id) = laid.button_at(vx, vy) {
                                    focus.set(&id);
                                }
                                let chosen = if std::mem::take(&mut click) {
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
                                    match button.as_str() {
                                        "play" => {
                                            sim = Sim::new();
                                            particles.items.clear();
                                            meta_applied = false;
                                            panel = None;
                                            yaw = 0.0;
                                            pitch = 0.0;
                                            screens.reset("hud", false);
                                        }
                                        "how" => screens.push("how", false),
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
                                        "panel_close" => panel = None,
                                        "reactor-" => {
                                            sim.reactor_throttle =
                                                (sim.reactor_throttle - 0.1).clamp(0.0, 1.0);
                                            sim.reactor_auto = false;
                                        }
                                        "reactor+" => {
                                            sim.reactor_throttle =
                                                (sim.reactor_throttle + 0.1).clamp(0.0, 1.0);
                                            sim.reactor_auto = false;
                                        }
                                        "reactor_auto" => {
                                            sim.reactor_auto = !sim.reactor_auto;
                                        }
                                        "rod" => {
                                            let p = sim.player_id;
                                            sim.install_rod(p);
                                        }
                                        "helm-" => {
                                            sim.helm_throttle =
                                                (sim.helm_throttle - 0.15).clamp(-1.0, 1.0);
                                        }
                                        "helm+" => {
                                            sim.helm_throttle =
                                                (sim.helm_throttle + 0.15).clamp(-1.0, 1.0);
                                        }
                                        "trim-" => {
                                            sim.ballast_trim =
                                                (sim.ballast_trim - 0.2).clamp(-1.0, 1.0);
                                        }
                                        "trim+" => {
                                            sim.ballast_trim =
                                                (sim.ballast_trim + 0.2).clamp(-1.0, 1.0);
                                        }
                                        "sonar" => sim.sonar_ping(),
                                        "decon" => {
                                            sim.deconstruct_ammo();
                                        }
                                        "treat_self" => {
                                            let p = sim.player_id;
                                            sim.treat(p, p, 1.5);
                                        }
                                        other => {
                                            if let Some(rest) = other.strip_prefix("craft") {
                                                if let Ok(i) = rest.parse::<usize>() {
                                                    let p = sim.player_id;
                                                    sim.start_craft(p, i);
                                                }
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
                        click = false;
                        activate = false;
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

                        fps_frames += 1;
                        fps_time += dt;
                        fps_worst = fps_worst.max(dt);
                        if fps_time >= 2.0 {
                            eprintln!(
                                "fps {:.1} (frame avg {:.2}ms worst {:.1}ms) screen={top} leg={:?}",
                                fps_frames as f32 / fps_time,
                                fps_time * 1000.0 / fps_frames.max(1) as f32,
                                fps_worst * 1000.0,
                                sim.mission.leg
                            );
                            fps_frames = 0;
                            fps_time = 0.0;
                            fps_worst = 0.0;
                        }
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
// Offscreen probes (--bench / --shot share the renderer setup)
// ---------------------------------------------------------------------------

fn parse_size(args: &[String], default: (u32, u32)) -> (u32, u32) {
    args.iter()
        .position(|a| a == "--size")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| {
            let (a, b) = v.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or(default)
}

fn parse_frames(args: &[String], default: usize) -> usize {
    args.iter()
        .position(|a| a == "--frames")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

struct Probe {
    renderer: Renderer,
    meshes: Meshes,
    mats: Mats,
    target: wgpu::Texture,
    view: wgpu::TextureView,
    bw: u32,
    bh: u32,
}

fn make_probe(args: &[String], label: &str, default_size: (u32, u32)) -> Probe {
    let (bw, bh) = parse_size(args, default_size);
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
    println!("probe adapter: {}", adapter.get_info().name);
    let wanted = wgpu::Features::PRIMITIVE_INDEX
        | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
        | wgpu::Features::TEXTURE_COMPRESSION_BC
        | wgpu::Features::MULTI_DRAW_INDIRECT_COUNT
        | redox_render::PROFILER_FEATURES;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some(label),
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
    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("maratrauma_probe_target"),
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
    Probe {
        renderer,
        meshes,
        mats,
        target,
        view,
        bw,
        bh,
    }
}

fn probe_frame(
    probe: &mut Probe,
    sim: &Sim,
    particles: &Particles,
    eye: Vec3,
    yaw: f32,
) -> Vec<RenderObject> {
    let fwd = Vec3::new(yaw.cos(), 0.0, yaw.sin());
    let cam_rot = Quat::from_rotation_arc(Vec3::NEG_Z, fwd.normalize());
    let camera = Camera::new(
        1.05,
        probe.bw as f32 / probe.bh as f32,
        0.1,
        240.0,
    );
    probe.renderer.camera_uniform.update(&camera, eye, cam_rot);
    probe.renderer.update_camera_buffer();
    let lights = make_lights(sim, eye);
    let objects = scene_objects(
        &probe.renderer,
        sim,
        particles,
        &probe.meshes,
        &probe.mats,
        false,
        None,
    );
    let fv = FrameView::new(&camera, &objects, &lights);
    probe
        .renderer
        .render_frame_view(&fv, &probe.view)
        .expect("probe render");
    let _ = probe.renderer.device.poll(wgpu::PollType::wait_indefinitely());
    objects
}

fn bench(args: &[String]) -> bool {
    let frames = parse_frames(args, 600);
    let mut probe = make_probe(args, "maratrauma_bench", (1920, 1080));
    let mut sim = Sim::new();
    sim.ai_all = true;
    let mut particles = Particles::default();
    let mut times_ms: Vec<f32> = Vec::with_capacity(frames);
    let dt = 1.0 / 60.0;
    for _ in 0..frames {
        let frame_start = Instant::now();
        if sim.over {
            sim = Sim::new();
            sim.ai_all = true;
            particles.items.clear();
        }
        sim.step(dt, None);
        for event in sim.take_events() {
            burst_for_event(&mut particles, &probe.mats, &sim, event);
        }
        particles.update(dt);
        let crew = &sim.crew[sim.player_id];
        let eye = crew.eye_pos();
        let yaw = crew.yaw;
        probe_frame(&mut probe, &sim, &particles, eye, yaw);
        times_ms.push(frame_start.elapsed().as_secs_f32() * 1000.0);
    }
    times_ms.sort_by(|a, b| a.total_cmp(b));
    let n = times_ms.len();
    let avg = times_ms.iter().sum::<f32>() / n as f32;
    let p50 = times_ms[n / 2];
    let p95 = times_ms[(n as f32 * 0.95) as usize].min(times_ms[n - 1]);
    println!(
        "bench {}x{} frames={} avg={avg:.2}ms p50={p50:.2}ms p95={p95:.2}ms fps={:.1} leg={:?} kills={} hull={:.2}",
        probe.bw,
        probe.bh,
        n,
        1000.0 / avg,
        sim.mission.leg,
        sim.kills,
        sim.hull
    );
    println!("gpu: {}", probe.renderer.gpu_profiler.report());
    true
}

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
        label: Some("maratrauma_readback"),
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
    let frames = parse_frames(args, 960);
    let mut probe = make_probe(args, "maratrauma_shot", (1280, 720));
    let out_dir = std::path::PathBuf::from("/tmp/gigatool/mara_shots");
    std::fs::create_dir_all(&out_dir).expect("create shot dir");
    let mut sim = Sim::new();
    sim.ai_all = true;
    let mut particles = Particles::default();
    let dt = 1.0 / 60.0;
    for frame in 0..frames {
        if sim.over {
            sim = Sim::new();
            sim.ai_all = true;
            particles.items.clear();
        }
        sim.step(dt, None);
        for event in sim.take_events() {
            burst_for_event(&mut particles, &probe.mats, &sim, event);
        }
        particles.update(dt);
        let crew = &sim.crew[sim.player_id];
        let eye = crew.eye_pos();
        let yaw = crew.yaw;
        probe_frame(&mut probe, &sim, &particles, eye, yaw);
        if (frame + 1) % 240 == 0 {
            let pixels = read_texture(
                &probe.renderer.device,
                &probe.renderer.queue,
                &probe.target,
                probe.bw,
                probe.bh,
            );
            let path = out_dir.join(format!("shot_{:04}.png", frame + 1));
            image::save_buffer(&path, &pixels, probe.bw, probe.bh, image::ColorType::Rgba8)
                .expect("write png");
            println!(
                "wrote {} (leg {:?} depth {:.0} hull {:.2} kills {})",
                path.display(),
                sim.mission.leg,
                sim.depth,
                sim.hull,
                sim.kills
            );
        }
    }
    true
}
