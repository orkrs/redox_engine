//! The legacy two-phase meshlet path must work with WebGPU default limits.

mod common;

use redox_render::virtual_geometry::{
    gpu_cull::{CullParamsUniform, VgGpuCull},
    indirect::IndirectDrawBuffer,
};

#[test]
fn legacy_meshlet_phases_share_a_submit_without_validation_errors() {
    let _guard = common::lock_gpu();
    let Some(adapter) = common::adapter() else {
        assert!(
            std::env::var_os("REDOX_TEST_REQUIRE_GPU").is_none(),
            "a GPU adapter is required for this test run"
        );
        eprintln!("no GPU adapter; skipping legacy meshlet culling");
        return;
    };
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("request device with default limits");
    eprintln!(
        "legacy meshlet GPU regression: {:?}; uniform limit {}",
        adapter.get_info(),
        device.limits().min_uniform_buffer_offset_alignment
    );

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let cull = VgGpuCull::new(&device);
    let storage = |label| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: 256,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        })
    };
    let instance = storage("empty instance");
    let meshlet = storage("empty meshlet");
    let indirect = IndirectDrawBuffer::new(&device, 4, "legacy vg test");
    let hiz = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("legacy vg test Hi-Z"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = hiz.create_view(&Default::default());
    let sampler = device.create_sampler(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    for cull_mode in 0..=1 {
        let params = CullParamsUniform {
            planes: [[0.0; 4]; 6],
            camera_pos: [0.0; 4],
            view_proj: [[0.0; 4]; 4],
            hiz_size: [4.0; 2],
            hiz_mip_count: 1,
            hiz_enabled: 0,
            cull_mode,
            reject_capacity: 4,
            _pad: [0; 2],
        };
        cull.record_dispatch(
            &device,
            &mut encoder,
            &queue,
            &params,
            &instance,
            &meshlet,
            &indirect,
            1,
            &view,
            &sampler,
            cull_mode == 0,
        );
    }
    queue.submit([encoder.finish()]);
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("wait for GPU");
    let error = pollster::block_on(scope.pop());
    assert!(
        error.is_none(),
        "legacy two-phase cull validation failed: {error:?}"
    );
}
