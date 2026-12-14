//! F2-04 step 1: the GPU frustum cull counts only visible instances (the
//! behind-camera cube is culled). Draw submission still uses the CPU path.
//! Skipped without a GPU.

#![allow(clippy::unwrap_used)]

mod common;

use redox_math::{Aabb, Mat4, Quat, Vec3};
use redox_render::camera::Camera;
use redox_render::frame::FrameView;
use redox_render::light::{DirectionalLight, LightScene};
use redox_render::material::Material;
use redox_render::mesh::primitive::create_cube;
use redox_render::resource::ibl::read_texture_ktx2;
use redox_render::shadow::ShadowClass;
use redox_render::systems::RenderObject;

const SIZE: u32 = 128;

#[test]
fn gpu_cull_counts_only_visible_instances() {
    let Some(adapter) = common::adapter() else {
        return;
    };
    let Some(mut renderer) = common::renderer(&adapter, SIZE) else {
        return;
    };
    renderer.set_forward_gpu_cull(true);
    let mesh = renderer.upload_mesh(&create_cube());
    let material = renderer.add_material(Material::solid(Vec3::ONE));
    let target_tex = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("forward_cull_target"),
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
    let target = target_tex.create_view(&Default::default());
    let camera = Camera::new(0.9, 1.0, 0.1, 50.0);
    renderer
        .camera_uniform
        .update(&camera, Vec3::ZERO, Quat::IDENTITY);
    renderer.update_camera_buffer();
    let lights = LightScene::new(DirectionalLight::new(
        Vec3::new(0.3, -0.5, -1.0),
        Vec3::ONE,
        2.0,
    ));
    let object = |center: Vec3, id: u32| RenderObject {
        id,
        shadow_class: ShadowClass::Auto,
        deforms: false,
        pose_version: 0,
        model_matrix: Mat4::from_translation(center),
        color: [1.0; 4],
        mesh_index: mesh,
        material_index: material,
        bounds: Aabb::from_center_size(center, Vec3::ONE),
    };
    let objects = vec![
        object(Vec3::new(0.0, 0.0, -5.0), 0),
        object(Vec3::new(0.0, 0.0, 10.0), 1),
    ];
    // Two frames: the first schedules the count readback, the second consumes it.
    for _ in 0..2 {
        let view = FrameView::new(&camera, &objects, &lights);
        renderer.render_frame_view(&view, &target).unwrap();
        let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
    }
    assert_eq!(renderer.forward_visible_count(), Some(1));

    // Parity: the indirect-drawn frame must match the CPU-drawn frame at the
    // cube's centre pixel (both render the same single visible cube).
    let read_frame = |renderer: &redox_render::Renderer| {
        read_texture_ktx2(&renderer.device, &renderer.queue, &target_tex, false)
            .unwrap()
            .levels
            .swap_remove(0)
    };
    let centre = ((SIZE / 2) * SIZE + SIZE / 2) as usize * 4;
    let gpu_pixels = read_frame(&renderer);
    let gpu_centre = gpu_pixels[centre];
    renderer.set_forward_gpu_cull(false);
    {
        let view = FrameView::new(&camera, &objects, &lights);
        renderer.render_frame_view(&view, &target).unwrap();
        let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
    }
    let cpu_pixels = read_frame(&renderer);
    let cpu_centre = cpu_pixels[centre];
    // In this rig the cube's front face is darker than the sky clear colour, which
    // distinguishes "cube drawn" from "nothing drawn" on both paths.
    assert!(
        cpu_centre < cpu_pixels[0],
        "sanity: CPU path draws the dark cube at centre ({cpu_centre} vs corner {})",
        cpu_pixels[0]
    );
    assert!(
        gpu_centre.abs_diff(cpu_centre) <= 2,
        "GPU indirect draw should match CPU draw at centre: gpu={gpu_centre} cpu={cpu_centre}"
    );
}
