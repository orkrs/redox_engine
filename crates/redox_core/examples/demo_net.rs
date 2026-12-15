//! Net + gameplay combo demo (F14-02): client prediction and snapshot
//! replication over an in-process loopback wire.
//!
//! The green box is the local avatar: WASD input is applied immediately
//! (prediction), sent to the authoritative server sim, and reconciled when
//! server snapshots come back. The orange box is the server-driven remote
//! avatar, replicated at 20 Hz and rendered by the client 100 ms in the
//! past (interpolation delay trades latency for smoothness).
//!
//! Run:       cargo run --example demo_net -p redox_core --release
//! Self-test: cargo run --example demo_net -p redox_core --release -- --selftest
//!            (loopback handshake + reliable input/snapshot round trip)
//! Voice:     ... --selftest-voice (opus encode -> loopback -> decode)

// Demo code: panicking on setup failure is acceptable here.
#![allow(clippy::unwrap_used)]

#[path = "common/renderdoc.rs"]
mod renderdoc;

use std::time::{Duration, Instant};

use redox_core::config::EngineConfig;
use redox_core::window::RunClosure;
use redox_core::window::create_window;
use redox_input::InputState;
use redox_math::{Aabb, Mat4, Quat, Vec3};
use redox_net::{
    Channel, ClientId, LoopbackConditions, LoopbackWire, NetClient, NetServer, PredictionBuffer,
    Transport, smooth_correction,
};
use redox_render::camera::Camera;
use redox_render::context::RenderContext;
use redox_render::frame::FrameView;
use redox_render::light::{DirectionalLight, LightScene};
use redox_render::material::Material;
use redox_render::mesh::primitive;
use redox_render::{RenderObject, Renderer};
use redox_ui::UiContext;
use winit::keyboard::KeyCode;

const DT: f32 = 1.0 / 60.0;
const FRAME: Duration = Duration::from_millis(16);
const SPEED: f32 = 6.0;
const SNAPSHOT_EVERY: u64 = 3; // 20 Hz at 60 ticks/s
const INTERP_DELAY_TICKS: u64 = 6; // 100 ms

/// Deterministic avatar step shared by prediction and the server sim:
/// accelerate toward the input direction, clamp speed, integrate, clamp
/// to the arena. Pure function of (state, input) — the F10-03 pattern.
fn step_avatar(pos: Vec3, input: (i8, i8)) -> Vec3 {
    let dir = Vec3::new(f32::from(input.0), 0.0, f32::from(input.1));
    let target_vel = if dir.length_squared() > 0.0 {
        dir.normalize() * SPEED
    } else {
        Vec3::ZERO
    };
    let vel = target_vel; // direct velocity set: same math both sides
    let next = pos + vel * DT;
    Vec3::new(next.x.clamp(-14.0, 14.0), 0.5, next.z.clamp(-9.0, 9.0))
}

fn encode_input(tick: u64, input: (i8, i8)) -> Vec<u8> {
    let mut out = Vec::with_capacity(10);
    out.extend_from_slice(&tick.to_le_bytes());
    out.push(input.0 as u8);
    out.push(input.1 as u8);
    out
}

fn decode_input(bytes: &[u8]) -> Option<(u64, (i8, i8))> {
    let tick = u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?);
    Some((tick, (bytes[8] as i8, bytes[9] as i8)))
}

fn encode_snapshot(tick: u64, pos: Vec3) -> Vec<u8> {
    let mut out = Vec::with_capacity(20);
    out.extend_from_slice(&tick.to_le_bytes());
    for v in [pos.x, pos.z] {
        out.extend_from_slice(&((v * 1000.0) as i32).to_le_bytes());
    }
    out
}

fn decode_snapshot(bytes: &[u8]) -> Option<(u64, Vec3)> {
    let tick = u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?);
    let x = i32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?) as f32 / 1000.0;
    let z = i32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?) as f32 / 1000.0;
    Some((tick, Vec3::new(x, 0.5, z)))
}

struct Pair {
    server: NetServer<LoopbackTransport>,
    client: NetClient<LoopbackTransport>,
}

type LoopbackTransport = redox_net::LoopbackTransport;

fn pump(server: &mut NetServer<LoopbackTransport>, client: &mut NetClient<LoopbackTransport>) {
    server.poll(FRAME);
    client.poll(FRAME);
}

fn selftest() -> bool {
    let wire = LoopbackWire::new(LoopbackConditions {
        latency: Duration::ZERO,
        jitter: Duration::ZERO,
        loss: 0.0,
        duplicate: 0.0,
        seed: 1,
    });
    let mut server = NetServer::new(wire.server());
    let mut client = NetClient::new(wire.client(ClientId(1)));
    pump(&mut server, &mut client);

    let mut server_pos = Vec3::new(-10.0, 0.5, 0.0);
    let mut last_snapshot: Option<(u64, Vec3)> = None;
    for tick in 0..600u64 {
        // Client drives +X for the first 300 ticks, then stops.
        let input = if tick < 300 { (1, 0) } else { (0, 0) };
        client
            .send(Channel::Reliable, &encode_input(tick, input))
            .unwrap();
        pump(&mut server, &mut client);
        while let Some(bytes) = server.recv(ClientId(1), Channel::Reliable) {
            if let Some((_, inp)) = decode_input(&bytes) {
                server_pos = step_avatar(server_pos, inp);
            }
        }
        if tick % SNAPSHOT_EVERY == 0 {
            server
                .send(
                    ClientId(1),
                    Channel::Snapshots,
                    &encode_snapshot(tick, server_pos),
                )
                .unwrap();
        }
        pump(&mut server, &mut client);
        while let Some((_snap_tick, bytes)) = client.recv_snapshot() {
            last_snapshot = decode_snapshot(&bytes);
        }
    }
    let moved = server_pos.x > -4.0;
    let synced = last_snapshot.is_some_and(|(_, p)| (p - server_pos).length() < 0.05);
    println!(
        "selftest: server avatar at {server_pos:?}, last snapshot {last_snapshot:?} -> {}",
        if moved && synced { "PASS" } else { "FAIL" }
    );
    moved && synced
}

fn selftest_voice() -> bool {
    use redox_voice::jitter::{JitterBuffer, Playout};
    let wire = LoopbackWire::new(LoopbackConditions::default());
    let mut server = NetServer::new(wire.server());
    let mut client = NetClient::new(wire.client(ClientId(1)));
    pump(&mut server, &mut client);

    let Ok(mut encoder) = redox_voice::OpusEncoder::new() else {
        println!("selftest-voice: libopus unavailable on this host, skipped");
        return true;
    };
    let Ok(mut decoder) = redox_voice::OpusDecoder::new() else {
        println!("selftest-voice: libopus decoder unavailable, skipped");
        return true;
    };

    // 440 Hz sine, 1 second of 20 ms frames.
    let mut pcm_all: Vec<i16> = Vec::new();
    for n in 0..960 * 50 {
        let t = n as f32 / 48_000.0;
        pcm_all.push((f32::sin(2.0 * std::f32::consts::PI * 440.0 * t) * 12_000.0) as i16);
    }
    let mut jitter = JitterBuffer::new();
    let mut sent = 0u32;
    let mut received: Vec<i16> = Vec::new();
    let mut packets = 0u32;
    for frame in pcm_all.chunks_exact(960) {
        let Ok(bytes) = encoder.encode(frame) else {
            continue;
        };
        let mut msg = Vec::with_capacity(4 + bytes.len());
        msg.extend_from_slice(&sent.to_le_bytes());
        msg.extend_from_slice(&bytes);
        if client.send(Channel::Reliable, &msg).is_ok() {
            sent += 1;
        }
        pump(&mut server, &mut client);
        while let Some(msg) = server.recv(ClientId(1), Channel::Reliable) {
            let seq = u32::from_le_bytes(msg[..4].try_into().unwrap());
            jitter.push(seq, msg[4..].to_vec());
        }
        // Playout interleaved like a real receiver (one frame per pop):
        // pushing everything first would overflow the jitter cap and evict
        // the oldest packets before they can play.
        if let Some(playout) = jitter.pop() {
            match playout {
                Playout::Packet(_, bytes) => {
                    packets += 1;
                    received.extend_from_slice(&decoder.decode(&bytes).unwrap_or_default());
                }
                Playout::Plc(_) => {
                    received.extend_from_slice(&decoder.decode_plc().unwrap_or_default())
                }
            }
        }
    }
    for _ in 0..120 {
        pump(&mut server, &mut client);
        while let Some(msg) = server.recv(ClientId(1), Channel::Reliable) {
            let seq = u32::from_le_bytes(msg[..4].try_into().unwrap());
            jitter.push(seq, msg[4..].to_vec());
        }
    }
    while let Some(playout) = jitter.pop() {
        let pcm = match playout {
            Playout::Packet(_, bytes) => {
                packets += 1;
                decoder.decode(&bytes).unwrap_or_default()
            }
            Playout::Plc(_) => decoder.decode_plc().unwrap_or_default(),
        };
        received.extend_from_slice(&pcm);
    }
    // Playout may start a few frames into the stream (jitter warm-up):
    // search small sample shifts and report the best correlation (the
    // F10-04 measurement did the same alignment).
    let correlation_at = |shift: i64| -> f64 {
        let mut dot = 0.0f64;
        let mut na = 0.0f64;
        let mut nb = 0.0f64;
        for (i, a) in received.iter().enumerate() {
            let j = i as i64 + shift;
            if j < 0 || j as usize >= pcm_all.len() {
                continue;
            }
            let b = pcm_all[j as usize];
            dot += f64::from(*a) * f64::from(b);
            na += f64::from(*a).powi(2);
            nb += f64::from(b).powi(2);
        }
        dot / (na.sqrt() * nb.sqrt()).max(1e-9)
    };
    let correlation = (-4_800i64..=4_800)
        .step_by(960)
        .map(correlation_at)
        .fold(0.0f64, f64::max);
    let ok = packets >= 48 && correlation > 0.9;
    println!(
        "selftest-voice: sent {sent} packets, played {packets}, correlation {correlation:.3} -> {}",
        if ok { "PASS" } else { "FAIL" }
    );
    ok
}

fn main() {
    env_logger::init();
    redox_profile::init();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest-voice") {
        std::process::exit(if selftest_voice() { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--selftest") {
        std::process::exit(if selftest() { 0 } else { 1 });
    }
    windowed();
}

fn windowed() {
    let config = EngineConfig {
        window_title: "RedOx — net demo (prediction + replication)".to_string(),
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
    ctx.set_exposure(0.95);
    let mut ui_ctx = UiContext::new(&window, ctx.device(), ctx.surface_format());

    let cube = ctx.upload_mesh(&primitive::create_cube());
    let local_mat = ctx.add_material(Material::solid(Vec3::new(0.25, 0.85, 0.35)));
    let remote_mat = ctx.add_material(Material::solid(Vec3::new(0.9, 0.5, 0.15)));
    let floor_mat = ctx.add_material(Material::solid(Vec3::new(0.30, 0.34, 0.38)));

    let mut sun =
        DirectionalLight::new(Vec3::new(-0.45, 1.0, 0.55), Vec3::new(1.0, 0.94, 0.84), 2.0);
    sun.soft_shadows = false;
    sun.vsm = true;
    let lights = LightScene {
        directional: sun,
        ambient: Vec3::new(0.12, 0.14, 0.17),
        points: vec![],
        spots: vec![],
    };

    let wire = LoopbackWire::new(LoopbackConditions {
        latency: Duration::from_millis(35),
        jitter: Duration::from_millis(10),
        loss: 0.02,
        duplicate: 0.0,
        seed: 7,
    });
    let mut server = NetServer::new(wire.server());
    let mut client = NetClient::new(wire.client(ClientId(1)));
    pump(&mut server, &mut client);

    let mut input = InputState::new();
    let renderdoc = renderdoc::try_load();
    let mut capture_next = false;
    let mut last = Instant::now();
    let mut tick = 0u64;
    // Server authoritative avatars.
    let mut server_local = Vec3::new(-6.0, 0.5, 0.0);
    let mut server_remote = Vec3::new(6.0, 0.5, -4.0);
    // Client predicted local avatar + visual smoothing copy.
    let mut predicted = server_local;
    let mut visual_local = predicted;
    let mut buffer: PredictionBuffer<Vec3, (i8, i8)> = PredictionBuffer::new(512);
    // Client interpolation buffer for the remote avatar: (tick, pos).
    let mut remote_buffer: Vec<(u64, Vec3)> = Vec::new();

    event_loop
        .run_closure(move |event, elwt| match event {
            winit::event::Event::NewEvents(_) => input.begin_frame(),
            winit::event::Event::WindowEvent { event, .. } => {
                let consumed = ui_ctx.handle_window_event(&window, &event);
                input.process_window_event(&event);
                match &event {
                    winit::event::WindowEvent::KeyboardInput { event: key, .. }
                        if key.state == winit::event::ElementState::Pressed && !key.repeat =>
                    {
                        if let winit::keyboard::PhysicalKey::Code(KeyCode::F9) = key.physical_key {
                            capture_next = true;
                        }
                    }
                    _ => {}
                }
                let _ = consumed;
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
                        let _dt = last.elapsed().as_secs_f32().min(0.05);
                        last = Instant::now();

                        // Local input (camera is fixed, world axes are screen axes).
                        let ix = (input.keyboard.is_pressed(KeyCode::KeyD) as i8)
                            - (input.keyboard.is_pressed(KeyCode::KeyA) as i8);
                        let iz = (input.keyboard.is_pressed(KeyCode::KeyS) as i8)
                            - (input.keyboard.is_pressed(KeyCode::KeyW) as i8);
                        let local_input = (ix, iz);
                        predicted = step_avatar(predicted, local_input);
                        buffer.push(tick, local_input, predicted);
                        client
                            .send(Channel::Reliable, &encode_input(tick, local_input))
                            .ok();

                        // Server sim: apply client inputs, drive the remote avatar in a circle.
                        while let Some(bytes) = server.recv(ClientId(1), Channel::Reliable) {
                            if let Some((_, inp)) = decode_input(&bytes) {
                                server_local = step_avatar(server_local, inp);
                            }
                        }
                        let ang = tick as f32 * DT * 0.5;
                        server_remote = Vec3::new(ang.cos() * 6.0, 0.5, -4.0 + ang.sin() * 3.0);
                        if tick % SNAPSHOT_EVERY == 0 {
                            server
                                .send(ClientId(1), Channel::Snapshots, &encode_snapshot(tick, server_local))
                                .ok();
                            server
                                .send(ClientId(1), Channel::Snapshots, &encode_snapshot(tick + 1_000_000, server_remote))
                                .ok();
                        }
                        pump(&mut server, &mut client);

                        // Client: reconcile prediction from authoritative snapshots.
                        while let Some((_snap_tick, bytes)) = client.recv_snapshot() {
                            let Some((snap_tick, snap_pos)) = decode_snapshot(&bytes) else {
                                continue;
                            };
                            if snap_tick >= 1_000_000 {
                                remote_buffer.push((snap_tick - 1_000_000, snap_pos));
                            } else if let Some(&pred) = buffer.state_at(snap_tick) {
                                let err = pred.distance(snap_pos);
                                if err > 0.02 {
                                    predicted = snap_pos;
                                    for (_, inp) in buffer.recent_inputs(buffer.unacked()) {
                                        predicted = step_avatar(predicted, inp);
                                    }
                                }
                            }
                        }
                        let err = visual_local.distance(predicted);
                        visual_local = smooth_correction(visual_local, predicted, err, DT);
                        tick += 1;

                        // Remote render state: sample 100 ms in the past.
                        let render_tick = tick.saturating_sub(INTERP_DELAY_TICKS);
                        let remote_pos = sample_interp(&remote_buffer, render_tick)
                            .unwrap_or(server_remote);

                        let cam_pos = Vec3::new(0.0, 13.0, 15.0);
                        let look = Vec3::new(0.0, 0.5, 0.0);
                        let forward = (look - cam_pos).normalize();
                        let cam_rot = Quat::from_rotation_arc(Vec3::NEG_Z, forward);
                        let camera = Camera::new(
                            0.9,
                            ctx.config.width as f32 / ctx.config.height as f32,
                            0.1,
                            120.0,
                        );
                        ctx.camera_uniform.update(&camera, cam_pos, cam_rot);
                        ctx.update_camera_buffer();

                        let objects = vec![
                            flat_object(
                                &ctx,
                                Mat4::from_scale_rotation_translation(
                                    Vec3::new(32.0, 0.5, 20.0),
                                    Quat::IDENTITY,
                                    Vec3::new(0.0, -0.25, 0.0),
                                ),
                                cube,
                                floor_mat,
                            ),
                            flat_object(
                                &ctx,
                                Mat4::from_scale_rotation_translation(
                                    Vec3::ONE,
                                    Quat::IDENTITY,
                                    visual_local,
                                ),
                                cube,
                                local_mat,
                            ),
                            flat_object(
                                &ctx,
                                Mat4::from_scale_rotation_translation(
                                    Vec3::ONE,
                                    Quat::IDENTITY,
                                    remote_pos,
                                ),
                                cube,
                                remote_mat,
                            ),
                        ];
                        let fv = FrameView::new(&camera, &objects, &lights);
                        let output = match redox_render::acquire_surface_texture(ctx.surface()) {
                            Ok(o) => o,
                            Err(redox_render::SurfaceError::Outdated | redox_render::SurfaceError::Lost) => {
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

                        // HUD overlay: prediction depth + roles.
                        let mut encoder = ctx.device().create_command_encoder(
                            &wgpu::CommandEncoderDescriptor { label: Some("demo_net_ui") },
                        );
                        ui_ctx.begin_frame(&window);
                        let painter = ui_ctx.egui_ctx.layer_painter(egui::LayerId::new(
                            egui::Order::Foreground,
                            egui::Id::new("demo_net_ui"),
                        ));
                        painter.text(
                            egui::pos2(16.0, 16.0),
                            egui::Align2::LEFT_TOP,
                            format!(
                                "demo_net · green = you (predicted, {} unacked) · orange = server avatar (100 ms interp) · snapshot tick {tick}",
                                buffer.unacked()
                            ),
                            egui::FontId::proportional(18.0),
                            egui::Color32::WHITE,
                        );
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
                    }
                    _ => {}
                }
            }
            winit::event::Event::AboutToWait => window.request_redraw(),
            _ => {}
        })
        .unwrap();
}

fn sample_interp(buffer: &[(u64, Vec3)], tick: u64) -> Option<Vec3> {
    if buffer.is_empty() {
        return None;
    }
    if tick <= buffer[0].0 {
        return Some(buffer[0].1);
    }
    for pair in buffer.windows(2) {
        let (t0, p0) = pair[0];
        let (t1, p1) = pair[1];
        if tick >= t0 && tick <= t1 {
            if t1 == t0 {
                return Some(p1);
            }
            let a = (tick - t0) as f32 / (t1 - t0) as f32;
            return Some(p0.lerp(p1, a));
        }
    }
    buffer.last().map(|(_, p)| *p)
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
