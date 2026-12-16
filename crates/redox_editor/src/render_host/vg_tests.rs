use super::*;
use redox_render::virtual_geometry::{DagParams, build_vg_dag_asset, cache};

#[test]
fn editor_viewport_executes_baked_dag_and_virtual_shadow_pages_without_tsr() {
    // The full engine renderer has GL-only shader limitations independent of
    // this feature. This check is explicitly for its Vulkan editor path.
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()));
    let Ok(adapter) = adapter else {
        assert!(
            std::env::var_os("REDOX_REQUIRE_GPU").is_none(),
            "Vulkan adapter required"
        );
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    }))
    .expect("editor requests the normal engine device configuration");
    if !vg::supported(&device) {
        assert!(
            std::env::var_os("REDOX_REQUIRE_GPU").is_none(),
            "counted VG unsupported on {:?}",
            adapter.get_info()
        );
        return;
    }
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device.clone(), queue, &adapter, 96, 96);

    // Non-default geometry yields a test-specific cache key.
    let dir = std::env::temp_dir().join(format!("redox_editor_vg_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let model = dir.join("triangle.gltf");
    let positions = [[-1.731_f32, 0.1, 0.0], [1.731, 0.1, 0.0], [0.0, 3.421, 0.0]];
    let bin: Vec<u8> = positions
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    std::fs::write(dir.join("mesh.bin"), bin).expect("loose geometry");
    std::fs::write(
        &model,
        r#"{
      "asset":{"version":"2.0"},
      "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
      "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3",
                    "min":[-1.731,0.1,0],"max":[1.731,3.421,0]}],
      "bufferViews":[{"buffer":0,"byteLength":36}],
      "buffers":[{"uri":"mesh.bin","byteLength":36}]
    }"#,
    )
    .expect("valid glTF");
    let fixture = redox_asset::load_scene_from_path(&model).expect("fixture glTF");
    let mesh = redox_editor_viewport::gltf_mesh_to_render_mesh(&fixture.meshes[0]);
    let params = DagParams::default();
    let key = cache::dag_cache_key(&mesh, &params, 0);
    cache::store_cached_dag(
        key,
        &build_vg_dag_asset(&mesh, &params, 0).expect("fixture DAG"),
    );
    let item = ViewportDrawItem {
        entity_id: 17,
        transform: Transform::IDENTITY,
        mesh_path: Some(model),
        mesh_ref: None,
        material_overrides: vec![],
    };
    let camera = EditorCamera {
        eye: Vec3::new(0.0, 1.1, 3.5),
        pitch: 0.0,
        viewport_size: (96, 96),
        ..Default::default()
    };
    let mut pages = 0;
    for _ in 0..6 {
        host.render(
            &camera,
            std::slice::from_ref(&item),
            None,
            ViewportShading::Lit,
            None,
            None,
            None,
        );
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("wait for frame");
        pages = pages.max(
            host.renderer
                .as_ref()
                .expect("renderer")
                .vsm_dirty_pages_last_frame,
        );
    }
    let renderer = host.renderer.as_ref().expect("renderer");
    let vg = renderer.vg_system.as_ref().expect("VG system");
    assert!(
        renderer.vg_use_vis_path,
        "uses the DAG path rather than a classic substitute"
    );
    assert_eq!(vg.dag_instance_count(), 1);
    assert!(
        vg.dag_draw_count() > 0,
        "GPU traversal actually emitted draw commands"
    );
    assert!(pages > 0 && renderer.vsm_enabled, "VSM produced page work");
    assert!(!renderer.uses_tsr());
    assert_eq!(renderer.render_scale, 1.0);
    assert_eq!(renderer.msaa_sample_count, 1);
    eprintln!(
        "Vulkan {:?}: {} DAG draws, {pages} dirty VSM pages, TSR=false",
        adapter.get_info().device_type,
        vg.dag_draw_count()
    );

    host.render(
        &camera,
        &[item],
        Some(17),
        ViewportShading::Lit,
        None,
        None,
        None,
    );
    assert!(!host.renderer.as_ref().expect("renderer").vg_use_vis_path);
    assert_eq!(
        host.renderer
            .as_ref()
            .and_then(|r| r.vg_system.as_ref())
            .expect("VG system")
            .dag_instance_count(),
        0
    );
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("wait for fallback");
    let validation = pollster::block_on(scope.pop());
    assert!(validation.is_none(), "GPU validation: {validation:?}");
    let _ = std::fs::remove_file(format!(".cache/vg/{key:016x}.rdag"));
    let _ = std::fs::remove_dir_all(dir);
}
