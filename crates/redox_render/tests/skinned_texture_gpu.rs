//! F7-01: a skinned model renders with its imported texture through the
//! standard material path (no per-example PNG roundtrip).
//!
//! A one-bone quad carries a 2x2 solid rust-red texture via
//! `register_skinned_material`; the frame center must read red-dominant on
//! both the CPU and GPU skinning paths, and differ from a solid-white
//! control. Skipped without a GPU adapter (`REDOX_REQUIRE_GPU=1` fails).

#![allow(clippy::unwrap_used)]

mod common;

use std::slice;

use redox_anim::skinning::SkinnedGeometry;
use redox_anim::{DecodedImage, Pose, Skeleton, SkinnedMaterial, SkinnedModel};
use redox_math::{Mat4, Quat, Vec3};
use redox_render::camera::Camera;
use redox_render::frame::FrameView;
use redox_render::light::{DirectionalLight, LightScene};
use redox_render::resource::ibl::read_texture_ktx2;
use redox_render::systems::{RenderObject, register_skinned_material};
use redox_render::{Material, SkinnedMeshBinding};

const SIZE: u32 = 96;

fn quad_model() -> SkinnedModel {
    let skeleton = Skeleton::from_local_bind(vec![("root".to_string(), None, Mat4::IDENTITY)]);
    let geometry = SkinnedGeometry {
        positions: vec![
            [-1.0, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [1.0, 1.0, 0.0],
            [-1.0, 1.0, 0.0],
        ],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        joints: vec![[0, 0, 0, 0]; 4],
        weights: vec![[1.0, 0.0, 0.0, 0.0]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };
    SkinnedModel {
        skeleton,
        geometry,
        materials: vec![SkinnedMaterial {
            name: "skin".into(),
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 0.0,
            roughness: 0.9,
            base_color_image: Some(0),
            normal_image: None,
            metallic_roughness_image: None,
        }],
        images: vec![DecodedImage {
            width: 2,
            height: 2,
            rgba: vec![200, 60, 30, 255].repeat(4),
        }],
        ..Default::default()
    }
}

fn centre(pixels: &[u8]) -> (i32, i32, i32) {
    let i = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
    (pixels[i] as i32, pixels[i + 1] as i32, pixels[i + 2] as i32)
}

fn render_centre(
    renderer: &mut redox_render::Renderer,
    camera: &Camera,
    lights: &LightScene,
    view: &wgpu::TextureView,
    target: &wgpu::Texture,
    obj: &RenderObject,
) -> (i32, i32, i32) {
    let frame = FrameView::new(camera, slice::from_ref(obj), lights);
    renderer.render_frame_view(&frame, view).expect("frame");
    let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
    let pixels = read_texture_ktx2(&renderer.device, &renderer.queue, target, false)
        .unwrap()
        .levels
        .swap_remove(0);
    centre(&pixels)
}

#[test]
fn skinned_model_renders_with_its_imported_texture() {
    let _gpu = common::lock_gpu();
    let Some(adapter) = common::adapter() else {
        if std::env::var_os("REDOX_REQUIRE_GPU").is_some() {
            panic!("REDOX_REQUIRE_GPU is set but no adapter is available");
        }
        return;
    };
    let Some(mut renderer) = common::renderer(&adapter, SIZE) else {
        return;
    };
    renderer.enable_taa(false);
    let camera = Camera::new(0.9, 1.0, 0.1, 50.0);
    renderer
        .camera_uniform
        .update(&camera, Vec3::ZERO, Quat::IDENTITY);
    renderer.update_camera_buffer();
    let mut lights = LightScene::new(DirectionalLight::new(
        Vec3::new(0.3, -0.6, -1.0),
        Vec3::ONE,
        2.5,
    ));
    lights.ambient = Vec3::splat(0.4);

    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("skinned_texture_target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());

    let model = quad_model();
    let textured_slot =
        register_skinned_material(&mut renderer, &model).expect("model material registers");
    let white_slot = renderer.add_material(Material::solid(Vec3::ONE));
    let mut binding = SkinnedMeshBinding::new(&mut renderer, &model.geometry, 0.25);
    let skin = Pose::identity(1).skin_matrices(&model.skeleton);

    let mesh_slot = binding.mesh_slot;
    let make_object = |material_index: usize| RenderObject {
        id: 1,
        shadow_class: redox_render::shadow::ShadowClass::Auto,
        deforms: false,
        pose_version: 0,
        model_matrix: Mat4::from_translation(Vec3::new(0.0, 0.0, -3.0)),
        color: [1.0; 4],
        mesh_index: mesh_slot,
        material_index,
        bounds: redox_math::Aabb::from_center_size(Vec3::new(0.0, 0.0, -3.0), Vec3::splat(2.0)),
    };
    let textured_obj = make_object(textured_slot);
    let white_obj = make_object(white_slot);

    // CPU skinning path.
    assert!(binding.update(&renderer, &skin));
    let (r, g, b) = render_centre(
        &mut renderer,
        &camera,
        &lights,
        &view,
        &target,
        &textured_obj,
    );
    assert!(
        r > g + 25 && r > b + 40,
        "textured skin should read rust-red on CPU path, got ({r},{g},{b})"
    );

    // GPU skinning path agrees within tolerance.
    assert!(
        binding.update_gpu(&renderer, &skin),
        "gpu skinning available"
    );
    let (r2, g2, b2) = render_centre(
        &mut renderer,
        &camera,
        &lights,
        &view,
        &target,
        &textured_obj,
    );
    assert!(
        (r - r2).abs() <= 12 && (g - g2).abs() <= 12 && (b - b2).abs() <= 12,
        "GPU path drifted from CPU: cpu=({r},{g},{b}) gpu=({r2},{g2},{b2})"
    );

    // Control: solid white material on the same shaped quad reads neutral.
    assert!(binding.update(&renderer, &skin));
    let (wr, wg, wb) = render_centre(&mut renderer, &camera, &lights, &view, &target, &white_obj);
    assert!(
        (wr - wg).abs() < 25 && (wg - g).abs() > 30,
        "control should be neutral and clearly different: white=({wr},{wg},{wb}) textured=({r},{g},{b})"
    );
}
