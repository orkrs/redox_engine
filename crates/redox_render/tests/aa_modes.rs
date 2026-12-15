//! AA defaults + per-mode frame cost at 1920x1080 on a demo-like scene
//! (floor, a hero, coins, crates — few objects, so the bill is the
//! screen-space passes). Prints a table, asserts nothing in the bench;
//! the invariant test pins that creation defaults select exactly one AA
//! path. Run with
//! `cargo test --release -p redox_render --test aa_modes -- --ignored --nocapture`.
//! Skipped without a GPU.

#![allow(clippy::unwrap_used)]

mod common;

use redox_math::{Aabb, Mat4, Quat, Vec3};
use redox_render::Renderer;
use redox_render::camera::Camera;
use redox_render::frame::FrameView;
use redox_render::light::{DirectionalLight, LightScene};
use redox_render::material::Material;
use redox_render::mesh::primitive::{create_cube, create_sphere};
use redox_render::shadow::ShadowClass;
use redox_render::systems::RenderObject;

const W: u32 = 1920;
const H: u32 = 1080;
const WARMUP: usize = 5;
const FRAMES: usize = 30;

#[derive(Clone, Copy)]
enum Mode {
    /// Fresh renderer, no setter calls (what a host that forgets the setters gets).
    Defaults,
    Sharp,
    Taa,
    None,
    /// Both flags forced on (the pre-fix creation state, reproduced via the
    /// public fields after entering TAA so the MSAA targets exist).
    Both,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Defaults => "creation defaults",
            Mode::Sharp => "sharp (MSAA+SMAA+RCAS)",
            Mode::Taa => "taa",
            Mode::None => "none",
            Mode::Both => "sharp+taa (bug state)",
        }
    }
}

fn apply(renderer: &mut Renderer, mode: Mode) {
    match mode {
        Mode::Defaults => {}
        Mode::Sharp => renderer.set_aa_sharp(true),
        Mode::Taa => renderer.enable_taa(true),
        Mode::None => {
            renderer.enable_taa(false);
            renderer.set_aa_sharp(false);
        }
        Mode::Both => {
            renderer.enable_taa(true);
            renderer.aa_sharp = true;
        }
    }
}

fn object(mesh: usize, material: usize, center: Vec3, scale: Vec3) -> RenderObject {
    RenderObject {
        id: 0,
        shadow_class: ShadowClass::Auto,
        deforms: false,
        pose_version: 0,
        model_matrix: Mat4::from_scale_rotation_translation(scale, Quat::IDENTITY, center),
        color: [1.0; 4],
        mesh_index: mesh,
        material_index: material,
        bounds: Aabb::from_center_size(center, scale),
    }
}

fn target(device: &wgpu::Device) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("aa_modes_target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn median(mut values: Vec<f32>) -> f32 {
    values.sort_by(f32::total_cmp);
    values[values.len() / 2]
}

struct Sample {
    gpu_ms: f32,
    cpu_ms: f32,
    aa_sharp: bool,
    taa_enabled: bool,
    msaa: u32,
}

fn measure(adapter: &wgpu::Adapter, mode: Mode) -> Option<Sample> {
    let mut renderer = common::renderer_sized(adapter, W, H)?;
    apply(&mut renderer, mode);

    let floor_mesh = renderer.upload_mesh(&create_cube());
    let hero_mesh = renderer.upload_mesh(&create_sphere(0.5, 24));
    let coin_mesh = renderer.upload_mesh(&create_sphere(0.28, 18));
    let floor_mat = renderer.add_material(Material::solid(Vec3::new(0.30, 0.36, 0.32)));
    let crate_mat = renderer.add_material(Material::solid(Vec3::new(0.55, 0.38, 0.22)));
    let hero_mat = renderer.add_material(Material::solid(Vec3::new(0.85, 0.45, 0.25)));
    let mut coin_mat = Material::solid(Vec3::new(1.0, 0.75, 0.2));
    coin_mat.emissive = Vec3::new(1.6, 1.1, 0.25);
    let coin_mat = renderer.add_material(coin_mat);

    let mut objects = vec![object(
        floor_mesh,
        floor_mat,
        Vec3::new(0.0, -0.25, 0.0),
        Vec3::new(48.0, 0.5, 48.0),
    )];
    objects.push(object(
        hero_mesh,
        hero_mat,
        Vec3::new(0.0, 1.4, 0.0),
        Vec3::new(1.4, 2.8, 1.4),
    ));
    for (x, z) in [
        (4.0f32, -3.0f32),
        (-6.0, 3.0),
        (8.0, 6.0),
        (6.0, 2.0),
        (-7.0, 5.0),
        (10.0, -6.0),
        (-11.0, -4.0),
        (3.0, 9.0),
        (-4.0, -10.0),
        (12.0, 7.0),
        (-13.0, 1.0),
    ] {
        objects.push(object(
            coin_mesh,
            coin_mat,
            Vec3::new(x, 1.0, z),
            Vec3::ONE,
        ));
    }
    for (x, z) in [(4.0f32, -3.0f32), (-6.0, 3.0), (8.0, 6.0)] {
        objects.push(object(
            floor_mesh,
            crate_mat,
            Vec3::new(x, 0.6, z),
            Vec3::splat(1.2),
        ));
    }

    let target = target(&renderer.device);
    let camera = Camera::new(0.9, W as f32 / H as f32, 0.1, 500.0);
    let mut sun = DirectionalLight::new(
        Vec3::new(-0.45, 1.0, 0.55),
        Vec3::new(1.0, 0.94, 0.84),
        2.2,
    );
    sun.vsm = true;
    let lights = LightScene::new(sun);
    renderer
        .camera_uniform
        .update(&camera, Vec3::new(0.0, 7.0, 15.0), Quat::IDENTITY);
    renderer.update_camera_buffer();

    let mut gpu = Vec::with_capacity(FRAMES);
    let mut cpu = Vec::with_capacity(FRAMES);
    for step in 0..WARMUP + FRAMES {
        let view = FrameView::new(&camera, &objects, &lights);
        renderer.render_frame_view(&view, &target).unwrap();
        let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
        if step >= WARMUP {
            gpu.push(renderer.gpu_profiler.total_ms());
            cpu.push(renderer.last_frame_cpu_timings().total_ms());
        }
    }
    Some(Sample {
        gpu_ms: median(gpu),
        cpu_ms: median(cpu),
        aa_sharp: renderer.aa_sharp,
        taa_enabled: renderer.taa_enabled,
        msaa: renderer.msaa_sample_count,
    })
}

#[test]
#[ignore = "benchmark: run in release with --ignored --nocapture"]
fn aa_mode_cost_table() {
    let _lock = common::lock_gpu();
    let Some(adapter) = common::adapter() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    println!("| mode | aa_sharp | taa | msaa | GPU ms (median) | CPU ms (median) |");
    println!("|---|---|---|---|---|---|");
    for mode in [
        Mode::Defaults,
        Mode::Sharp,
        Mode::Taa,
        Mode::None,
        Mode::Both,
    ] {
        match measure(&adapter, mode) {
            Some(s) => println!(
                "| {} | {} | {} | {} | {:.3} | {:.3} |",
                mode.name(),
                s.aa_sharp,
                s.taa_enabled,
                s.msaa,
                s.gpu_ms,
                s.cpu_ms
            ),
            None => println!("| {} | no device |||||", mode.name()),
        }
    }
}

/// Creation defaults must select exactly one AA path: the Sharp pipeline and
/// TAA are mutually exclusive (see `renderer/aa.rs` setters), and a host that
/// never calls the setters (the windowed examples) must not pay for both.
#[test]
#[ignore = "gpu test: run with --ignored"]
fn aa_defaults_are_mutually_exclusive() {
    let _lock = common::lock_gpu();
    let Some(adapter) = common::adapter() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let Some(mut renderer) = common::renderer(&adapter, 64) else {
        eprintln!("no device, skipping");
        return;
    };
    assert!(
        !(renderer.aa_sharp && renderer.taa_enabled),
        "creation defaults enable both Sharp AA and TAA"
    );
    renderer.enable_taa(true);
    assert!(
        renderer.taa_enabled && !renderer.aa_sharp,
        "enable_taa(true) must leave Sharp AA off"
    );
    renderer.set_aa_sharp(true);
    assert!(
        renderer.aa_sharp && !renderer.taa_enabled,
        "set_aa_sharp(true) must leave TAA off"
    );
}
