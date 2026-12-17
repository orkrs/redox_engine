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
    let texture = dir.join("albedo.png");
    image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))
        .save(&texture)
        .unwrap();
    std::fs::write(
        &model,
        r#"{
      "asset":{"version":"2.0"},
      "images":[{"uri":"albedo.png"}],
      "textures":[{"source":0}],
      "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
      "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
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
        editor_world: None,
        editor_material_graph: None,
        entity_id: 17,
        transform: Transform::IDENTITY,
        mesh_path: Some(model),
        mesh_ref: None,
        material_overrides: vec![],
    };
    {
        let renderer = host.renderer.as_mut().expect("renderer");
        let before = host.mesh_cache.resolve(renderer, None, &item).unwrap();
        let bin = dir.join("mesh.bin");
        let original = std::fs::read(&bin).unwrap();
        let mut updated = original.clone();
        updated[..4].copy_from_slice(&(-2.2_f32).to_le_bytes());

        let wait_for = |host_cache: &mut redox_editor_viewport::asset_bridge::ViewportMeshCache,
                        renderer: &mut _,
                        mutation_at: std::time::Instant,
                        resolved: &dyn Fn(bool, bool) -> bool| {
            let deadline = mutation_at + std::time::Duration::from_secs(5);
            loop {
                host_cache.clear_missing();
                let mesh = host_cache.resolve(renderer, None, &item).unwrap();
                let diagnosed = host_cache.missing_entities().contains_key(&item.entity_id);
                if resolved(std::sync::Arc::ptr_eq(&before, &mesh), diagnosed) {
                    break (mesh, mutation_at.elapsed());
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "reload did not reach expected state"
                );
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
        };
        // Model the exporter writing all but the final byte, then completing it.
        std::fs::write(&bin, &updated[..35]).unwrap();
        let broken_at = std::time::Instant::now();
        let (_, detection) = wait_for(
            &mut host.mesh_cache,
            renderer,
            broken_at,
            &|same, diagnosed| same && diagnosed,
        );
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&bin)
            .unwrap()
            .write_all(&updated[35..])
            .unwrap();
        let repaired_at = std::time::Instant::now();
        let (newer, recovery) = wait_for(
            &mut host.mesh_cache,
            renderer,
            repaired_at,
            &|same, diagnosed| !same && !diagnosed,
        );
        assert_ne!(before.mesh_slot, newer.mesh_slot);
        eprintln!("viewport external BIN 35/36: detected={detection:?}, recovered={recovery:?}");

        image::RgbaImage::from_pixel(2, 1, image::Rgba([0, 255, 0, 255]))
            .save(&texture)
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(270));
        let textured = host.mesh_cache.resolve(renderer, None, &item).unwrap();
        assert_eq!(textured.material_slot, newer.material_slot);
        assert!(host.mesh_cache.missing_entities().is_empty());

        let model = item.mesh_path.as_ref().unwrap();
        let hidden = model.with_extension("gltf.saving");
        std::fs::rename(model, &hidden).unwrap();
        host.mesh_cache.clear_missing();
        let still_visible = host
            .mesh_cache
            .resolve(renderer, None, &item)
            .expect("temporarily absent model source must keep its last good viewport mesh");
        assert!(std::sync::Arc::ptr_eq(&textured, &still_visible));
        std::thread::sleep(std::time::Duration::from_millis(270));
        assert!(std::sync::Arc::ptr_eq(
            &textured,
            &host.mesh_cache.resolve(renderer, None, &item).unwrap(),
        ));
        assert!(
            host.mesh_cache
                .missing_entities()
                .contains_key(&item.entity_id)
        );
        std::fs::rename(hidden, model).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(270));
        host.mesh_cache.clear_missing();
        assert!(host.mesh_cache.resolve(renderer, None, &item).is_some());
        assert!(host.mesh_cache.missing_entities().is_empty());

        use redox_render::memory_budget::MemoryCategory::Meshes;
        let before_rejected_upload = host.mesh_cache.resolve(renderer, None, &item).unwrap();
        renderer.set_memory_limit(Meshes, Some(0));
        std::fs::write(&bin, &original).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(270));
        host.mesh_cache.clear_missing();
        let during_rejected_upload = host.mesh_cache.resolve(renderer, None, &item).unwrap();
        assert!(
            std::sync::Arc::ptr_eq(&before_rejected_upload, &during_rejected_upload),
            "rejected GPU upload must retain the previous drawable mesh (got slot {})",
            during_rejected_upload.mesh_slot,
        );
        assert!(host.mesh_cache.missing_entities()[&item.entity_id].contains("Meshes"));
        renderer.set_memory_limit(Meshes, None);
        std::thread::sleep(std::time::Duration::from_millis(270));
        host.mesh_cache.clear_missing();
        let after_budget_recovery = host.mesh_cache.resolve(renderer, None, &item).unwrap();
        assert!(!std::sync::Arc::ptr_eq(
            &before_rejected_upload,
            &after_budget_recovery
        ));
        assert!(host.mesh_cache.missing_entities().is_empty());

        std::thread::sleep(std::time::Duration::from_millis(270));
        let sample = |r: &redox_render::Renderer| {
            (
                r.registry.mesh_count(),
                r.registry.mesh_bytes(),
                r.registry.legacy_materials().len(),
                r.registry.legacy_textures.len(),
            )
        };
        host.mesh_cache.begin_frame(renderer);
        assert!(
            renderer.registry.mesh_by_slot(before.mesh_slot).is_some(),
            "a client still owns the original mesh"
        );
        drop(after_budget_recovery);
        let start = sample(renderer);
        for i in 0..8 {
            let mut edit = original.clone();
            edit[..4].copy_from_slice(&(-2.0_f32 - i as f32 * 0.125).to_le_bytes());
            std::fs::write(&bin, edit).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(270));
            host.mesh_cache.begin_frame(renderer);
            let latest = host.mesh_cache.resolve(renderer, None, &item).unwrap();
            assert!(latest.mesh_slot != usize::MAX);
            assert!(host.mesh_cache.missing_entities().is_empty());
        }
        host.mesh_cache.begin_frame(renderer);
        let end = sample(renderer);
        eprintln!(
            "8 reloads: start={start:?}, end={end:?} (mesh slots, mesh bytes, materials, textures)"
        );
        assert_eq!(
            end, start,
            "geometry-only edits must reuse unchanged viewport material/texture slots"
        );
        assert!(renderer.registry.mesh_by_slot(before.mesh_slot).is_some());
        let before_textures = sample(renderer);
        let stable_mat = textured.material_slot;
        let stable_tex = renderer
            .registry
            .legacy_material(stable_mat)
            .unwrap()
            .texture_index
            .unwrap();
        // Direct API negative controls keep the previous GPU content and reject foreign ownership.
        assert!(
            renderer
                .replace_viewport_albedo(stable_mat, &[1, 2, 3], 1, 1)
                .is_err()
        );
        assert!(
            renderer
                .replace_viewport_albedo(stable_mat, &[], u32::MAX, 1)
                .is_err()
        );
        let previous_limit =
            renderer.memory_limit(redox_render::memory_budget::MemoryCategory::Textures);
        renderer.set_memory_limit(
            redox_render::memory_budget::MemoryCategory::Textures,
            Some(0),
        );
        assert!(
            renderer
                .replace_viewport_albedo(stable_mat, &[255, 0, 0, 255], 1, 1)
                .unwrap_err()
                .contains("texture budget")
        );
        renderer.set_memory_limit(
            redox_render::memory_budget::MemoryCategory::Textures,
            previous_limit,
        );
        let ordinary = renderer.add_material(Material::solid(Vec3::ONE));
        assert!(
            renderer
                .replace_viewport_albedo(ordinary, &[0; 4], 1, 1)
                .is_err()
        );
        assert_eq!(
            gpu_first_texel(
                renderer,
                &renderer
                    .registry
                    .legacy_texture(stable_tex)
                    .unwrap()
                    .texture
            ),
            [0, 255, 0, 255]
        );
        let old_readback = submit_first_texel_copy(
            renderer,
            &renderer
                .registry
                .legacy_texture(stable_tex)
                .unwrap()
                .texture,
        );
        let valid_png = std::fs::read(&texture).unwrap();
        std::fs::write(&texture, [0]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(270));
        host.mesh_cache.begin_frame(renderer);
        let last_good = host.mesh_cache.resolve(renderer, None, &item).unwrap();
        assert_eq!(last_good.material_slot, stable_mat);
        assert!(
            host.mesh_cache
                .missing_entities()
                .contains_key(&item.entity_id)
        );
        assert_eq!(
            gpu_first_texel(
                renderer,
                &renderer
                    .registry
                    .legacy_texture(stable_tex)
                    .unwrap()
                    .texture
            ),
            [0, 255, 0, 255],
        );
        drop(last_good);
        std::fs::write(&texture, valid_png).unwrap();
        let before_textures = (
            before_textures.0,
            before_textures.1,
            before_textures.2 + 1,
            before_textures.3,
        );

        let geometry_lease = host.mesh_cache.resolve(renderer, None, &item).unwrap();
        let mut kept_geometry = 0;
        for i in 0..8 {
            let rgba = if i % 2 == 0 {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            };
            image::RgbaImage::from_pixel(1 + i % 2, 1, image::Rgba(rgba))
                .save(&texture)
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(270));
            host.mesh_cache.begin_frame(renderer);
            let latest = host.mesh_cache.resolve(renderer, None, &item).unwrap();
            kept_geometry += usize::from(std::sync::Arc::ptr_eq(&geometry_lease, &latest));
            assert_eq!(latest.material_slot, stable_mat);
            let material = renderer
                .registry
                .legacy_material(latest.material_slot)
                .unwrap();
            assert_eq!(material.texture_index, Some(stable_tex));
            let gpu = &renderer
                .registry
                .legacy_texture(material.texture_index.unwrap())
                .unwrap()
                .texture;
            assert_eq!(gpu.width(), 1 + i % 2);
            assert_eq!(gpu_first_texel(renderer, gpu), rgba);
        }
        host.mesh_cache.begin_frame(renderer);
        let after_textures = sample(renderer);
        assert_eq!(read_first_texel(renderer, &old_readback), [0, 255, 0, 255]);
        eprintln!(
            "8 PNG-only reloads: start={before_textures:?}, end={after_textures:?}; raw GPU texels matched"
        );
        eprintln!("PNG-only geometry generations retained: {kept_geometry}/8");
        assert_eq!(
            kept_geometry, 8,
            "texture-only edits must preserve the geometry lease"
        );
        drop(geometry_lease);
        assert_eq!(
            before_textures, after_textures,
            "changed PNG must not grow live slots"
        );
        let original_slot = before.mesh_slot;
        drop(before);
        host.mesh_cache.begin_frame(renderer);
        assert!(renderer.registry.mesh_by_slot(original_slot).is_none());
        // Restore the exact input needed for the baked-DAG smoke below.
        std::fs::write(&bin, original).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(270));
    }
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
        std::slice::from_ref(&item),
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
    let mut rendered_colors = [(0, 0), (0, 0)];
    for (index, rgba) in [[255, 0, 0, 255], [0, 255, 0, 255]].into_iter().enumerate() {
        image::RgbaImage::from_pixel(1 + index as u32, 1, image::Rgba(rgba))
            .save(&texture)
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(270));
        host.render(
            &camera,
            std::slice::from_ref(&item),
            None,
            ViewportShading::Unlit,
            None,
            None,
            None,
        );
        let png_path = dir.join(format!("albedo-render-{index}.png"));
        host.screenshot_to_png(&png_path).unwrap();
        let pixels = image::open(png_path).unwrap().to_rgba8();
        let red = pixels
            .pixels()
            .filter(|p| p[0] > p[1].saturating_add(32) && p[0] > p[2].saturating_add(32))
            .count();
        let green = pixels
            .pixels()
            .filter(|p| p[1] > p[0].saturating_add(32) && p[1] > p[2].saturating_add(32))
            .count();
        rendered_colors[index] = (red, green);
    }
    eprintln!("offscreen painted albedo pixels, red→green: {rendered_colors:?}");
    assert!(rendered_colors[0].0 > rendered_colors[1].0 + 100);
    assert!(rendered_colors[1].1 > rendered_colors[0].1 + 100);

    let model_path = item.mesh_path.as_ref().unwrap();
    let opaque = std::fs::read_to_string(model_path).unwrap();
    let mut masked_red = [0; 2];
    let mut masked_normals = [Vec::<u8>::new(), Vec::new()];
    image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 128]))
        .save(&texture)
        .unwrap();
    for (index, cutoff) in [0.25, 0.75].into_iter().enumerate() {
        let masked = opaque.replace(
            r#""materials":[{"pbrMetallicRoughness""#,
            &format!(
                r#""materials":[{{"alphaMode":"MASK","alphaCutoff":{cutoff},"pbrMetallicRoughness""#
            ),
        );
        assert_ne!(opaque, masked);
        std::fs::write(model_path, masked).unwrap();
        let decoded = redox_asset::load_scene_from_path(model_path).unwrap();
        assert_eq!(decoded.materials[0].alpha_cutoff, cutoff);
        assert!(matches!(
            decoded.materials[0].alpha_mode,
            redox_asset::GltfAlphaMode::Mask
        ));
        std::thread::sleep(std::time::Duration::from_millis(270));
        host.render(
            &camera,
            std::slice::from_ref(&item),
            None,
            ViewportShading::Unlit,
            None,
            None,
            None,
        );
        let renderer = host.renderer.as_ref().unwrap();
        masked_normals[index] = redox_render::resource::ibl::read_texture_ktx2(
            &renderer.device,
            &renderer.queue,
            &renderer.normal_texture,
            false,
        )
        .unwrap()
        .levels
        .swap_remove(0);
        let png_path = dir.join(format!("mask-cutoff-{index}.png"));
        host.screenshot_to_png(&png_path).unwrap();
        masked_red[index] = image::open(png_path)
            .unwrap()
            .to_rgba8()
            .pixels()
            .filter(|p| p[0] > p[1].saturating_add(32) && p[0] > p[2].saturating_add(32))
            .count();
    }
    let normal_difference = masked_normals[0]
        .chunks_exact(8)
        .zip(masked_normals[1].chunks_exact(8))
        .filter(|(low, high)| low[6..8] != high[6..8])
        .count();
    eprintln!("MASK normal/depth pass changed {normal_difference} encoded depth pixels");
    assert!(
        normal_difference > 1000,
        "mask must affect normal/depth coverage"
    );
    eprintln!("painted red pixels at MASK cutoffs 0.25 and 0.75: {masked_red:?}");
    assert!(
        masked_red[0] > 3000 && masked_red[1] < 100,
        "glTF material visibility must honor alphaCutoff"
    );
    let validation = pollster::block_on(scope.pop());
    assert!(validation.is_none(), "GPU validation: {validation:?}");
    let _ = std::fs::remove_file(format!(".cache/vg/{key:016x}.rdag"));
    let _ = std::fs::remove_dir_all(dir);
}

fn gpu_first_texel(renderer: &redox_render::Renderer, texture: &wgpu::Texture) -> [u8; 4] {
    let buffer = submit_first_texel_copy(renderer, texture);
    read_first_texel(renderer, &buffer)
}

fn submit_first_texel_copy(
    renderer: &redox_render::Renderer,
    texture: &wgpu::Texture,
) -> wgpu::Buffer {
    let buf = renderer.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("viewport texture regression readback"),
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = renderer.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: None,
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    renderer.queue.submit([enc.finish()]);
    buf
}

fn read_first_texel(renderer: &redox_render::Renderer, buf: &wgpu::Buffer) -> [u8; 4] {
    let slice = buf.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    renderer
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    rx.recv().unwrap().unwrap();
    let pixel = slice.get_mapped_range().unwrap()[..4].try_into().unwrap();
    buf.unmap();
    pixel
}

#[test]
fn gltf_blend_composes_sorted_surfaces_without_writing_opaque_depth() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    }))
    .unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device.clone(), queue, &adapter, 96, 96);
    let dir = std::env::temp_dir().join(format!("redox_gltf_blend_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let item = |name: &str, id, z| {
        let model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/gltf_blend")
            .join(format!("{name}.gltf"));
        ViewportDrawItem {
            editor_world: None,
            editor_material_graph: None,
            entity_id: id,
            transform: Transform {
                translation: Vec3::new(0.0, 0.0, z),
                ..Transform::IDENTITY
            },
            mesh_path: Some(model),
            mesh_ref: None,
            material_overrides: vec![],
        }
    };
    let red = item("red", 1, 0.5);
    let blue = item("blue", 2, -0.5);
    let green = item("green", 3, 0.0);
    let camera = EditorCamera {
        eye: Vec3::new(0.0, 0.0, 4.0),
        pitch: 0.0,
        viewport_size: (96, 96),
        ..Default::default()
    };
    let mut render = |name, objects: &[ViewportDrawItem], camera: &EditorCamera| {
        host.render(
            camera,
            objects,
            None,
            ViewportShading::Unlit,
            None,
            None,
            None,
        );
        let path = dir.join(format!("{name}.png"));
        host.screenshot_to_png(&path).unwrap();
        let image = image::open(path).unwrap().to_rgba8();
        let normal = {
            let renderer = host.renderer.as_ref().unwrap();
            redox_render::resource::ibl::read_texture_ktx2(
                &renderer.device,
                &renderer.queue,
                &renderer.normal_texture,
                false,
            )
            .unwrap()
            .levels
            .swap_remove(0)
        };
        let idx = ((48 * 96 + 48) * 8) as usize;
        (
            *image.get_pixel(48, 48),
            u16::from_le_bytes(normal[idx + 6..idx + 8].try_into().unwrap()),
        )
    };
    let only_background = render("background", &[], &camera);
    let overlap = render("overlap", &[red.clone(), blue.clone()], &camera);
    let reversed = render("reversed", &[blue.clone(), red.clone()], &camera);
    let swapped = render(
        "swapped",
        &[item("red", 1, -0.5), item("blue", 2, 0.5)],
        &camera,
    );
    let occluded = render("occluded", &[red, blue, green.clone()], &camera);
    let blocker = render("blocker", &[green], &camera);
    eprintln!(
        "BLEND center RGBA/encoded opaque depth: bg={only_background:?} overlap={overlap:?} reversed={reversed:?} swapped={swapped:?} occluded={occluded:?} blocker={blocker:?}"
    );
    let ortho = EditorCamera {
        ortho_half: Some(2.0),
        ..camera
    };
    let mut red_wide = item("red", 1, 0.5);
    red_wide.transform.translation.x = 4.0;
    red_wide.transform.scale.x = 6.0;
    let ortho_off_axis = render("ortho", &[red_wide, item("blue", 2, -0.5)], &ortho);
    eprintln!("BLEND ortho off-axis near-red center: {ortho_off_axis:?}");
    let validation = pollster::block_on(scope.pop());
    assert!(validation.is_none(), "GPU validation: {validation:?}");
    assert!(overlap.0[0] > overlap.0[2] + 15 && overlap.0[2] > only_background.0[2] + 10);
    assert_eq!(
        overlap, reversed,
        "submission order must not override camera depth"
    );
    assert!(swapped.0[2] > swapped.0[0] + 15 && swapped.0[0] > only_background.0[0] + 10);
    assert_eq!(
        overlap.1, only_background.1,
        "BLEND must not write opaque prepass depth"
    );
    assert_eq!(
        occluded.1, blocker.1,
        "the only opaque depth is the green blocker"
    );
    assert!(
        occluded.0[0] > 45 && occluded.0[1] > 45 && occluded.0[2] < 12,
        "opaque blocker must occlude the blue pane but not the red pane"
    );
    assert!(
        ortho_off_axis.0[0] > ortho_off_axis.0[2] + 15,
        "ortho must sort by depth along the view axis instead of radial distance"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn gltf_node_uses_first_primitive_of_referenced_document_mesh() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    }))
    .unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../redox_asset/tests/data/gltf_mesh_index_mapping.gltf");
    let decoded = redox_asset::load_scene_from_path(&model).unwrap();
    let item = ViewportDrawItem {
        editor_world: None,
        editor_material_graph: None,
        entity_id: 1,
        transform: Transform::IDENTITY,
        mesh_path: Some(model),
        mesh_ref: None,
        material_overrides: vec![],
    };
    let camera = EditorCamera {
        eye: Vec3::new(0.0, 0.0, 4.0),
        pitch: 0.0,
        viewport_size: (96, 96),
        ..Default::default()
    };
    host.render(
        &camera,
        &[item],
        None,
        ViewportShading::Unlit,
        None,
        None,
        None,
    );
    let path = std::env::temp_dir().join(format!("redox_gltf_index_{}.png", std::process::id()));
    host.screenshot_to_png(&path).unwrap();
    let image = image::open(&path).unwrap().to_rgba8();
    let pixel = image.get_pixel(48, 48);
    eprintln!(
        "Mesh1 after two Mesh0 primitives: node index={:?}, painted RGBA={pixel:?}",
        decoded.nodes[1].mesh_index
    );
    let validation = pollster::block_on(scope.pop());
    assert!(validation.is_none(), "GPU validation: {validation:?}");
    assert!(
        pixel[2] > 170 && pixel[0] < 15 && pixel[1] < 15,
        "visible Mesh1 is blue, not a primitive from unused Mesh0"
    );
    assert_eq!(decoded.nodes[1].mesh_index, Some(2));
    let baked = redox_editor_ui::packager::load_mesh_for_vg(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../redox_asset/tests/data/gltf_mesh_index_mapping.gltf"),
    )
    .unwrap();
    let correct = redox_editor_viewport::gltf_mesh_to_render_mesh(&decoded.meshes[2]);
    assert_eq!(baked.vertices[0].position, correct.vertices[0].position);
    assert_eq!(baked.vertices[0].position, [-0.75, -0.75, 0.0]);
    let _ = std::fs::remove_file(path);
}

#[test]
fn gltf_viewport_paints_all_primitives_of_selected_mesh_only() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    }))
    .unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../redox_asset/tests/data/gltf_selected_mesh_parts.gltf");
    let dir = std::env::temp_dir().join(format!("redox_gltf_parts_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let model = dir.join("fixture.gltf");
    let original = std::fs::read(&fixture).unwrap();
    std::fs::write(&model, &original).unwrap();
    let item = ViewportDrawItem {
        editor_world: None,
        editor_material_graph: None,
        entity_id: 1,
        transform: Transform::IDENTITY,
        mesh_path: Some(model.clone()),
        mesh_ref: None,
        material_overrides: vec![],
    };
    let camera = EditorCamera {
        eye: Vec3::new(0.0, 0.0, 4.0),
        pitch: 0.0,
        viewport_size: (96, 96),
        ..Default::default()
    };
    let mut draw = |stage| {
        host.render(
            &camera,
            std::slice::from_ref(&item),
            None,
            ViewportShading::Unlit,
            None,
            None,
            None,
        );
        let path = dir.join(format!("{stage}.png"));
        host.screenshot_to_png(&path).unwrap();
        let image = image::open(&path).unwrap().to_rgba8();
        let colors = image.pixels().fold([0, 0, 0], |mut colors, rgba| {
            for c in 0..3 {
                if rgba[c] > 170 && rgba[(c + 1) % 3] < 15 && rgba[(c + 2) % 3] < 15 {
                    colors[c] += 1;
                }
            }
            colors
        });
        (
            colors,
            host.mesh_cache
                .missing_entities()
                .contains_key(&item.entity_id),
        )
    };
    let (colors, had_error) = draw("initial");
    eprintln!("Selected Mesh1: painted red/green/blue pixels={colors:?}");
    assert!(!had_error);
    assert!(
        colors[0] > 100 && colors[2] > 100,
        "both selected materials must show"
    );
    assert_eq!(colors[1], 0, "unreferenced mesh must not render");
    std::fs::write(&model, b"{").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(270));
    let (broken, diagnosed) = draw("broken");
    assert_eq!(broken, colors, "failed reload must retain both parts");
    assert!(diagnosed);
    std::fs::write(&model, original).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(270));
    let (restored, diagnosed) = draw("restored");
    assert_eq!(restored, colors);
    assert!(!diagnosed);
    let validation = pollster::block_on(scope.pop());
    assert!(validation.is_none(), "GPU validation: {validation:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn active_gltf_scene_draws_shared_mesh_in_parent_space() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    }))
    .unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../redox_asset/tests/data/gltf_node_instances.gltf");
    let dir = std::env::temp_dir().join(format!("redox_gltf_nodes_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let model = dir.join("fixture.gltf");
    let original = std::fs::read(&fixture).unwrap();
    std::fs::write(&model, &original).unwrap();
    let item = ViewportDrawItem {
        editor_world: None,
        editor_material_graph: None,
        entity_id: 1,
        transform: Transform::IDENTITY,
        mesh_path: Some(model.clone()),
        mesh_ref: None,
        material_overrides: vec![],
    };
    let camera = EditorCamera {
        eye: Vec3::new(0.0, 0.0, 4.0),
        pitch: 0.0,
        viewport_size: (96, 96),
        ..Default::default()
    };
    let mut draw = |stage| {
        host.render(
            &camera,
            std::slice::from_ref(&item),
            None,
            ViewportShading::Unlit,
            None,
            None,
            None,
        );
        let path = dir.join(format!("{stage}.png"));
        host.screenshot_to_png(&path).unwrap();
        let image = image::open(&path).unwrap().to_rgba8();
        let colors = image.enumerate_pixels().fold([[0; 3]; 4], |mut colors, (x, y, rgba)| {
            let quadrant = usize::from(x >= 48) + 2 * usize::from(y >= 48);
            for c in 0..3 {
                if rgba[c] > 170 && rgba[(c + 1) % 3] < 15 && rgba[(c + 2) % 3] < 15 {
                    colors[quadrant][c] += 1;
                }
            }
            colors
        });
        (
            colors,
            host.mesh_cache
                .missing_entities()
                .contains_key(&item.entity_id),
        )
    };
    let (colors, had_error) = draw("initial");
    eprintln!("Active glTF scene RGB counts by quadrant TL,TR,BL,BR: {colors:?}");
    assert!(!had_error);
    assert!(colors[0][2] > 70, "blue standalone node in top left");
    assert!(colors[1][0] > 40, "shared child under transformed parent in top right");
    assert!(colors[2][0] > 70, "primary shared mesh in bottom left");
    assert!(colors.iter().all(|rgb| rgb[1] == 0), "inactive scene must not draw");
    assert_eq!(colors[3], [0; 3], "bottom right remains empty");
    std::fs::write(&model, b"{").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(270));
    let (broken, diagnosed) = draw("broken");
    assert_eq!(broken, colors, "failed reload must retain both parts");
    assert!(diagnosed);
    std::fs::write(&model, original).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(270));
    let (restored, diagnosed) = draw("restored");
    assert_eq!(restored, colors);
    assert!(!diagnosed);
    drop(draw);
    let imported = host.mesh_cache.resolve_all(host.renderer.as_mut().unwrap(), None, &item).unwrap();
    assert_eq!((imported.meshes.len(), imported.draws.len()), (2, 3));
    assert_eq!(imported.draws[0].0, imported.draws[2].0);
    assert_ne!(imported.draws[0].0, imported.draws[1].0);
    assert!((imported.draws[2].1.w_axis.truncate() - Vec3::new(1.3, 0.75, 0.0)).length() < 1e-6);
    let validation = pollster::block_on(scope.pop());
    assert!(validation.is_none(), "GPU validation: {validation:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn gltf_mirrored_parent_keeps_single_sided_mesh_visible() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../redox_asset/tests/data/gltf_mirrored_instances.gltf");
    let item = ViewportDrawItem {
        editor_world: None,
        editor_material_graph: None,
        entity_id: 1, transform: Transform::IDENTITY, mesh_path: Some(fixture),
        mesh_ref: None, material_overrides: vec![],
    };
    let camera = EditorCamera {
        eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default()
    };
    let screenshot = std::env::temp_dir().join(format!("redox_gltf_mirror_{}.png", std::process::id()));
    let mut draw = |stage: &[ViewportDrawItem]| {
        host.render(&camera, stage, None, ViewportShading::Unlit, None, None, None);
        host.screenshot_to_png(&screenshot).unwrap();
        let image = image::open(&screenshot).unwrap().to_rgba8();
        let reds = image.enumerate_pixels().fold([0; 2], |mut acc, (x, _, pixel)| {
            if pixel[0] > 170 && pixel[1] < 15 && pixel[2] < 15 {
                acc[usize::from(x >= 48)] += 1;
            }
            acc
        });
        let renderer = host.renderer.as_ref().unwrap();
        let normal = redox_render::resource::ibl::read_texture_ktx2(
            &renderer.device, &renderer.queue, &renderer.normal_texture, false,
        ).unwrap().levels.swap_remove(0);
        let sample = |x: usize| {
            let at = (48 * 96 + x) * 8 + 6;
            u16::from_le_bytes(normal[at..at + 2].try_into().unwrap())
        };
        (reds, [sample(31), sample(65)])
    };
    let empty = draw(&[]);
    let both = draw(std::slice::from_ref(&item));
    eprintln!("single-sided normal/mirror red counts and depth: empty={empty:?} both={both:?}");
    let objects: Vec<_> = host.object_scratch.iter().skip(1).cloned().collect();
    assert_eq!(objects.len(), 2);
    assert_eq!(objects[0].material_index, objects[1].material_index);
    assert_ne!(objects[0].mesh_index, objects[1].mesh_index);
    let target = host.viewport.color_view().clone();
    let renderer = host.renderer.as_mut().unwrap();
    let mut light = renderer.light_uniform;
    light.dir_direction = [0.0, 0.0, 1.0, 0.0]; // Toward the light, not ray direction.
    renderer.update_light_buffer(&light);
    renderer.set_vsm_enabled(true);
    assert!(!renderer.uses_tsr());
    let mut counts = [0; 2];
    for (i, active) in [&objects[..1], &objects[..]].into_iter().enumerate() {
        renderer.invalidate_shadow_region(&objects.iter().map(|object| object.bounds).collect::<Vec<_>>());
        for _ in 0..3 {
            renderer.render_frame_into(active, &target).unwrap();
        }
        counts[i] = count_mirror_test_vsm_samples(renderer);
    }
    eprintln!("single-sided VSM written samples: ordinary only, both={counts:?}");
    assert!(counts[0] > 4 && counts[1] > counts[0] + 4, "mirrored geometry must also cast");
    let validation = pollster::block_on(scope.pop());
    assert!(validation.is_none(), "GPU validation: {validation:?}");
    assert!(both.0[0] > 120 && both.0[1] > 120, "both front faces must be painted");
    assert_ne!(both.1[0], empty.1[0], "normal instance writes opaque depth");
    assert_ne!(both.1[1], empty.1[1], "mirrored instance writes opaque depth");
    assert_eq!(both.1[0], both.1[1]);
    let _ = std::fs::remove_file(screenshot);
}

fn count_mirror_test_vsm_samples(renderer: &Renderer) -> u32 {
    let texture = &renderer.vsm_pages_tex;
    let (width, height, layers) = (texture.width(), texture.height(), texture.depth_or_array_layers());
    let dimension = wgpu::TextureViewDimension::D2Array;
    let ty = "texture_2d_array<f32>";
    let load = "textureLoad(atlas, vec2<i32>(p.xy * 4u), i32(p.z), 0).r";
    let src = format!(
        r#"
        @group(0) @binding(0) var atlas: {ty};
        @group(0) @binding(1) var<storage, read_write> count: atomic<u32>;
        @compute @workgroup_size(8, 8, 1)
        fn main(@builtin(global_invocation_id) p: vec3<u32>) {{
            if (p.x * 4u >= {width}u || p.y * 4u >= {height}u || p.z >= {layers}u) {{ return; }}
            let depth = {load};
            if (depth > 0.00001 && depth < 0.99999) {{ atomicAdd(&count, 1u); }}
        }}
    "#
    );
    let device = &renderer.device;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("glTF mirrored VSM depth readback"),
        source: wgpu::ShaderSource::Wgsl(src.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let count = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(dimension),
        ..Default::default()
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: count.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(width.div_ceil(32), height.div_ceil(32), layers);
    }
    encoder.copy_buffer_to_buffer(&count, 0, &output, 0, 4);
    renderer.queue.submit([encoder.finish()]);
    let slice = output.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let result = u32::from_le_bytes(slice.get_mapped_range().unwrap()[..4].try_into().unwrap());
    output.unmap();
    result
}

#[test]
fn gltf_two_bone_clip_moves_only_the_weighted_half_at_fixed_times() {
    verify_gltf_skin_preview(false);
}

#[test]
fn loose_gltf_skin_viewport_recovers_and_tracks_animation_only_bin_edits() {
    verify_gltf_skin_preview(true);
}

fn verify_gltf_skin_preview(loose: bool) {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
    let file_name = if loose { "two_bone_translation_loose.gltf" } else { "two_bone_translation.gltf" };
    let original = std::fs::read(data.join(file_name)).unwrap();
    let scratch = std::env::temp_dir().join(format!("redox_gltf_skin_work_{}_{loose}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let fixture = scratch.join("fixture.gltf");
    std::fs::write(&fixture, &original).unwrap();
    if loose {
        // A second independent glTF reuses both resources. White albedo keeps
        // the original red material silhouette used by the GPU assertions.
        let mut json: serde_json::Value = serde_json::from_slice(&original).unwrap();
        json["images"] = serde_json::json!([{"uri": "Layer.png"}]);
        json["textures"] = serde_json::json!([{"source": 0}]);
        json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = serde_json::json!({"index": 0});
        let shared_model = serde_json::to_vec(&json).unwrap();
        std::fs::write(&fixture, &shared_model).unwrap();
        std::fs::write(scratch.join("peer.gltf"), &shared_model).unwrap();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, 255]))
            .save(scratch.join("Layer.png")).unwrap();
    }
    let edited = if loose { scratch.join("Lift.bin") } else { fixture.clone() };
    let original_edited = if loose { std::fs::read(data.join("Lift.bin")).unwrap() } else { original.clone() };
    std::fs::write(&edited, &original_edited).unwrap();

    let mut world = redox_ecs::World::new();
    let req = redox_editor_ui::AssetSpawnRequest::new(fixture.clone());
    let preview = crate::app::imported_preview(&req.path).expect("picked asset has imported clips");
    assert_eq!(preview.0, vec![("Lift".to_string(), 1.0)]);
    let mut assets = loose.then(|| redox_asset::AssetRegistry::scan(&scratch).unwrap().0);
    let entity = crate::app::place_asset_preview(
        &mut world, &req, "Lift", Some(preview), assets.as_ref(),
    );
    let item = crate::render_entities::collect_viewport_draws(&world).into_iter()
        .find(|draw| draw.entity_id == entity.id()).expect("placed mesh in viewport");
    let camera = EditorCamera {
        eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default()
    };
    let screenshot = std::env::temp_dir().join(format!("redox_gltf_skin_{}_{loose}.png", std::process::id()));
    let mut mean_y = [[0.0; 2]; 3];
    for (i, time) in [0.0, 0.5, 1.0].into_iter().enumerate() {
        world.get_component_mut::<redox_editor_core::markers::SceneAnimationPreview>(entity).unwrap().time = time;
        host.render(&camera, std::slice::from_ref(&item), None, ViewportShading::Unlit, Some(&scratch), None, Some(&world));
        host.screenshot_to_png(&screenshot).unwrap();
        let image = image::open(&screenshot).unwrap().to_rgba8();
        let mut sums = [0; 2];
        let mut counts = [0; 2];
        for (x, y, pixel) in image.enumerate_pixels() {
            if pixel[0] > 170 && pixel[1] < 15 && pixel[2] < 15 {
                let col = usize::from(x >= 48);
                counts[col] += 1;
                sums[col] += y;
            }
        }
        assert!(counts.into_iter().all(|count| count > 40),
            "both strips drawn at t={time}; counts={counts:?}, diagnostics={:?}",
            host.mesh_cache.missing_entities());
        mean_y[i] = std::array::from_fn(|c| sums[c] as f32 / counts[c] as f32);
        eprintln!("RedOx two-bone clip t={time}: count={counts:?} meanY={:?}", mean_y[i]);
    }
    let other = world.spawn();
    world.add_component(other, redox_anim::SkinnedMesh {
        skeleton: 0, clip: "Lift".to_string(), time: 0.0,
    });
    let second = ViewportDrawItem {
        editor_world: None,
        editor_material_graph: None,
        entity_id: other.id(),
        transform: Transform { translation: Vec3::new(0.0, -0.75, 0.0), ..Transform::IDENTITY },
        ..item.clone()
    };
    let pair = [item.clone(), second];
    host.render(&camera, &pair, None, ViewportShading::Unlit, Some(&scratch), None, Some(&world));
    let snapshots = |host: &RenderHost| {
        let objects = &host.object_scratch[1..];
        assert_eq!(objects.len(), 2);
        assert!(objects.iter().all(|object| object.deforms));
        objects.iter().map(|object| (object.mesh_index, object.bounds, object.pose_version))
            .collect::<Vec<_>>()
    };
    let current = snapshots(&host);
    assert_ne!(current[0].0, current[1].0, "instanced poses must not share mutable GPU slots");
    assert!((current[0].1.max.y - 1.3).abs() < 1e-5, "Tight motion bounds include lifted strip");
    assert!((current[1].1.max.y + 0.45).abs() < 1e-5, "Other pose remains at rest");
    host.render(&camera, &pair, None, ViewportShading::Unlit, Some(&scratch), None, Some(&world));
    assert_eq!(snapshots(&host), current, "paused pose reuses slot, bounds and version");

    host.screenshot_to_png(&screenshot).unwrap();
    let before = image::open(&screenshot).unwrap().to_rgba8();
    if loose {
        std::fs::write(&edited, &original_edited[..original_edited.len()-1]).unwrap();
    } else {
        std::fs::write(&edited, b"{").unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(270));
    host.render(&camera, &pair, None, ViewportShading::Unlit, Some(&scratch), None, Some(&world));
    let reason = host.mesh_cache.missing_entities().get(&entity.id()).expect("visible recovery diagnostic");
    if loose {
        assert!(reason.contains("expected 544 bytes but received 543"));
        eprintln!("Loose skin BIN 543/544: {reason}");
    }
    assert_eq!(snapshots(&host), current, "failed reload must retain both posed slots");
    host.screenshot_to_png(&screenshot).unwrap();
    assert!(image::open(&screenshot).unwrap().to_rgba8() == before,
        "failed reload must leave the painted frame unchanged");

    std::fs::write(&edited, &original_edited).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(270));
    host.render(&camera, &pair, None, ViewportShading::Unlit, Some(&scratch), None, Some(&world));
    assert!(host.mesh_cache.missing_entities().is_empty());
    assert_eq!(snapshots(&host)[0].1, current[0].1);
    assert_eq!(snapshots(&host)[1].1, current[1].1);
    host.screenshot_to_png(&screenshot).unwrap();
    assert!(image::open(&screenshot).unwrap().to_rgba8() == before,
        "restored source paints the same two independent poses");
    if loose {
        // Modify only the last animation key; the static mesh/material did
        // not change, so this catches a lost or stale skin dependency watch.
        let mut moved = original_edited.clone();
        let key = moved.len() - 8;
        moved[key..key + 4].copy_from_slice(&1.4_f32.to_le_bytes());
        std::fs::write(&edited, moved).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(270));
        host.render(&camera, &pair, None, ViewportShading::Unlit, Some(&scratch), None, Some(&world));
        let changed = snapshots(&host);
        assert!(host.mesh_cache.missing_entities().is_empty());
        assert!((changed[0].1.max.y - 1.7).abs() < 1e-5);
        assert_eq!(changed[1].1, current[1].1, "paused instance unaffected");
        host.screenshot_to_png(&screenshot).unwrap();
        assert_ne!(image::open(&screenshot).unwrap().to_rgba8(), before, "new clip reached GPU pixels");
        eprintln!("Loose BIN recovery and animation-only reimport: max Y 1.3 -> {:.3}", changed[0].1.max.y);
        verify_loose_skin_save_reopen(
            &mut host, &camera, &mut world, &item, &scratch, assets.as_mut().unwrap(), &screenshot,
        );
    }
    eprintln!("Two independent slots; paused and invalid reload retained; pose bounds={:?}", current);
    let validation = pollster::block_on(scope.pop());
    assert!(validation.is_none(), "GPU validation: {validation:?}");
    assert!((mean_y[0][0] - mean_y[2][0]).abs() < 0.5, "root-weighted strip stays fixed");
    assert!(mean_y[0][1] > mean_y[1][1] + 4.0 && mean_y[1][1] > mean_y[2][1] + 4.0,
            "child-weighted strip must move upward each sample");
    let _ = std::fs::remove_file(screenshot);
    let _ = std::fs::remove_dir_all(scratch);
}

fn verify_loose_skin_save_reopen(
    host: &mut RenderHost,
    camera: &EditorCamera,
    placed_world: &mut redox_ecs::World,
    placed_draw: &ViewportDrawItem,
    root: &std::path::Path,
    assets: &mut redox_asset::AssetRegistry,
    screenshot: &std::path::Path,
) {
    use redox_editor_core::markers::SceneAnimationPreview;
    use redox_editor_scene::SceneDocument;
    use redox_scene::AssetRefs;

    let guid = assets.guid_of("fixture.gltf").unwrap();
    // Authoring saves the placed rig with a non-default time, then the
    // dependency is renamed behind that saved scene's stale path hint.
    let first = placed_world.all_entities().find(|e| e.id() == placed_draw.entity_id).unwrap();
    let others: Vec<_> = placed_world.all_entities().filter(|e| *e != first).collect();
    for entity in others {
        placed_world.despawn(entity);
    }
    placed_world.get_component_mut::<SceneAnimationPreview>(first).unwrap().time = 0.65;
    host.render(camera, std::slice::from_ref(placed_draw), None, ViewportShading::Unlit,
        Some(root), None, Some(placed_world));
    host.screenshot_to_png(screenshot).unwrap();
    let original_frame = image::open(screenshot).unwrap().to_rgba8();

    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let saved = root.join("lift.scene.ron");
    SceneDocument::new("Lift").save_as(&saved, &registry, placed_world).unwrap();
    let persisted = std::fs::read_to_string(&saved).unwrap();
    assert!(persisted.contains("fixture.gltf"));
    assert!(persisted.contains(&guid.to_string()));
    assert!(!persisted.contains(root.to_string_lossy().as_ref()));
    let destination = "moved/deeper/renamed.gltf";
    let mut service = redox_editor_assets::AssetService::open(root).unwrap();
    let external = root.join("Lift.bin");
    let bytes = std::fs::read(&external).unwrap();
    std::fs::write(&external, &bytes[..bytes.len() - 1]).unwrap();
    assert!(service.move_asset("fixture.gltf", destination).is_err());
    assert_eq!(service.registry().guid_of("fixture.gltf"), Some(guid));
    assert!(!root.join(destination).exists());
    std::thread::sleep(std::time::Duration::from_millis(270));
    host.render(camera, std::slice::from_ref(placed_draw), None, ViewportShading::Unlit,
        Some(root), None, Some(placed_world));
    assert!(host.mesh_cache.missing_entities().contains_key(&first.id()));
    host.screenshot_to_png(screenshot).unwrap();
    assert!(image::open(screenshot).unwrap().to_rgba8() == original_frame,
        "rejected relocation and incomplete source must keep the last-good paused frame");
    std::fs::write(&external, &bytes).unwrap();
    eprintln!("Rejected truncated BIN relocation without changing GUID or the last-good frame");
    let mut undo_registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut undo_registry);
    let core = redox_editor_core::EditorContext::new(undo_registry);
    *core.world.lock() = std::mem::replace(placed_world, redox_ecs::World::new());
    let shared = ["Lift.bin", "Layer.png", "peer.gltf"].map(|file| {
        (file, std::fs::read(root.join(file)).unwrap())
    });
    let assert_peer = || {
        for (file, content) in &shared {
            assert_eq!(std::fs::read(root.join(file)).unwrap(), *content, "{file} unchanged");
        }
        let peer = redox_asset::load_scene_from_path(&root.join("peer.gltf")).unwrap();
        assert_eq!(peer.textures[0].rgba_bytes, [255, 255, 255, 255]);
        assert_eq!(peer.meshes[0].positions.len(), 12);
    };
    let assert_frame = |host: &mut RenderHost, expected_path: &str| {
        let mut reopened = redox_ecs::World::new();
        redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, root).unwrap();
        let entity = reopened.all_entities().next().unwrap();
        let refs = reopened.get_component::<AssetRefs>(entity).unwrap();
        assert_eq!(refs.get("MeshHandle").unwrap().path.as_deref(), Some(expected_path));
        assert_eq!(refs.get("MeshHandle").unwrap().guid.as_deref(), Some(guid.to_string().as_str()));
        let mut draws = crate::render_entities::collect_viewport_draws(&reopened);
        let fresh = redox_asset::AssetRegistry::scan_read_only(root).unwrap().0;
        crate::render_entities::resolve_project_draws(&mut draws, &fresh);
        host.render(camera, &draws, None, ViewportShading::Unlit, Some(root), None, Some(&reopened));
        assert!(host.mesh_cache.missing_entities().is_empty(),
            "reopened {expected_path}: {:?}", host.mesh_cache.missing_entities());
        host.screenshot_to_png(screenshot).unwrap();
        assert_eq!(image::open(screenshot).unwrap().to_rgba8(), original_frame);
    };
    use crate::app::{apply_editor_history, browser_move_asset, HistoryAction};
    assert_eq!(browser_move_asset(&core, &mut service, "fixture.gltf", destination).unwrap().guid, guid);
    assert_eq!(core.undo.lock().entries().len(), 1);
    assert_eq!(service.registry().guid_of(destination), Some(guid));
    assert_ne!(service.registry().guid_of("fixture.gltf"), Some(guid));
    assert_peer();
    assert_frame(host, destination);

    // Block each inverse direction with someone else's exact bytes. Failure
    // must not pop the undo/redo entry or overwrite the occupied destination.
    let collision = b"unrelated user asset";
    std::fs::write(root.join("fixture.gltf"), collision).unwrap();
    assert!(!apply_editor_history(&core, Some(&mut service), HistoryAction::Undo));
    assert_eq!(std::fs::read(root.join("fixture.gltf")).unwrap(), collision);
    assert_eq!(core.undo.lock().entries().len(), 1);
    assert_eq!(service.registry().guid_of(destination), Some(guid));
    std::fs::remove_file(root.join("fixture.gltf")).unwrap();
    assert!(apply_editor_history(&core, Some(&mut service), HistoryAction::Undo));
    assert_eq!(service.registry().guid_of("fixture.gltf"), Some(guid));
    assert!(!root.join(destination).exists());
    assert_eq!(core.undo.lock().redo_entries().len(), 1);
    assert_peer();
    assert_frame(host, "fixture.gltf");

    std::fs::write(root.join(destination), collision).unwrap();
    assert!(!apply_editor_history(&core, Some(&mut service), HistoryAction::Redo));
    assert_eq!(std::fs::read(root.join(destination)).unwrap(), collision);
    assert_eq!(core.undo.lock().redo_entries().len(), 1);
    assert_eq!(service.registry().guid_of("fixture.gltf"), Some(guid));
    std::fs::remove_file(root.join(destination)).unwrap();
    assert!(apply_editor_history(&core, Some(&mut service), HistoryAction::Redo));
    assert_eq!(service.registry().guid_of(destination), Some(guid));
    assert!(core.undo.lock().redo_entries().is_empty());
    assert_peer();
    assert_frame(host, destination);
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), persisted);
    eprintln!("Ordinary browser Move -> Undo -> Redo: stable GUID and identical saved-scene GPU frame; shared BIN, PNG and second glTF unchanged; both occupied-path failures kept history and existing bytes");
    drop(service);

    // Place an unrelated valid model at the old name before opening, to check
    // that the persisted GUID, not stale path existence, wins.
    let namesake = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../redox_asset/tests/data/gltf_node_instances.gltf");
    std::fs::copy(namesake, root.join("fixture.gltf")).unwrap();
    let (fresh_assets, _) = redox_asset::AssetRegistry::scan(root).unwrap();
    assert_ne!(fresh_assets.guid_of("fixture.gltf"), Some(guid));
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, root).unwrap();
    let entity = reopened.all_entities().next().unwrap();
    let reference = reopened.get_component::<AssetRefs>(entity).unwrap().get("MeshHandle").unwrap();
    assert_eq!(reference.guid.as_deref(), Some(guid.to_string().as_str()));
    assert_eq!(reference.path.as_deref(), Some(destination));
    let preview = reopened.get_component::<SceneAnimationPreview>(entity).unwrap();
    assert_eq!((&preview.clip[..], preview.time), ("Lift", 0.65));
    assert!(reopened.get_component::<redox_editor_ui::SkinPreviewClips>(entity).is_none());
    crate::app::sync_preview_catalog(&mut reopened, entity, &fresh_assets);
    assert_eq!(reopened.get_component::<redox_editor_ui::SkinPreviewClips>(entity).unwrap().0,
        vec![("Lift".to_string(), 1.0)]);
    let mut draws = crate::render_entities::collect_viewport_draws(&reopened);
    crate::render_entities::resolve_project_draws(&mut draws, &fresh_assets);
    host.render(camera, &draws, None, ViewportShading::Unlit, Some(root), None, Some(&reopened));
    host.screenshot_to_png(screenshot).unwrap();
    assert!(image::open(screenshot).unwrap().to_rgba8() == original_frame,
        "the exact authored paused pose is painted after reopening and renaming");
    assert!(host.mesh_cache.missing_entities().is_empty());
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), persisted, "opening is read-only");
    eprintln!("Saved paused pose survives cross-folder move and reopen with stable GUID, {destination}, Lift@0.65 and identical painted frame");

    // Delete the target while leaving the valid old path namesake. The authored
    // record still exists, but the unrelated file cannot masquerade as it.
    *assets = fresh_assets;
    assets.remove_asset(destination).unwrap();
    let mut missing_world = redox_ecs::World::new();
    let (_, report) = redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut missing_world, root).unwrap();
    assert!(report.warnings.iter().any(|warning| matches!(
        warning, redox_editor_scene::LoadWarning::MissingAsset { .. }
    )));
    let missing = missing_world.all_entities().next().unwrap();
    crate::app::sync_preview_catalog(&mut missing_world, missing, assets);
    assert!(missing_world.get_component::<redox_editor_ui::SkinPreviewClips>(missing).is_none());
    let mut draws = crate::render_entities::collect_viewport_draws(&missing_world);
    crate::render_entities::resolve_project_draws(&mut draws, assets);
    assert!(draws[0].mesh_ref.as_ref().unwrap().path.is_none());
    host.render(camera, &draws, None, ViewportShading::Unlit, Some(root), None, Some(&missing_world));
    assert!(host.mesh_cache.missing_entities().get(&missing.id())
        .is_some_and(|error| error.contains("not in this project")));
    eprintln!("Missing GUID retains saved state and diagnostics; existing old-path namesake is not drawn");
}

#[test]
fn imported_inspector_transport_drives_real_frames_and_keeps_authoring_undoable() {
    use redox_editor_core::{UndoStack, markers::SceneAnimationPreview, preview_transport::SkinPreviewTransport};
    use redox_editor_ui::skin_preview::{PreviewWidgets, advance_previews, show};

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../redox_asset/tests/data/two_bone_transport.gltf");
    let req = redox_editor_ui::AssetSpawnRequest::new(fixture);
    let catalog = crate::app::imported_preview(&req.path).unwrap();
    assert_eq!(catalog.0, vec![("Lift".to_string(), 1.0), ("Drop".to_string(), 1.0)]);
    let mut world = redox_ecs::World::new();
    let first = crate::app::place_asset_preview(&mut world, &req, "First", Some(catalog.clone()), None);
    let second = crate::app::place_asset_preview(&mut world, &req, "Second", Some(catalog), None);
    let draws = crate::render_entities::collect_viewport_draws(&world);
    let item = draws.iter().find(|draw| draw.entity_id == first.id()).unwrap();
    let other = draws.iter().find(|draw| draw.entity_id == second.id()).unwrap();
    let camera = EditorCamera {
        eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default()
    };
    let screenshot = std::env::temp_dir().join(format!("redox_transported_clip_{}.png", std::process::id()));
    let mut pose = |draw: &ViewportDrawItem, world: &redox_ecs::World| {
        host.render(&camera, std::slice::from_ref(draw), None, ViewportShading::Unlit,
            None, None, Some(world));
        host.screenshot_to_png(&screenshot).unwrap();
        let image = image::open(&screenshot).unwrap().to_rgba8();
        let (mut count, mut height) = (0, 0);
        for (x, y, p) in image.enumerate_pixels() {
            if x >= 48 && p[0] > 170 && p[1] < 15 && p[2] < 15 {
                count += 1;
                height += y;
            }
        }
        assert!(count > 40, "right animated strip must paint; diagnostics={:?}",
            host.mesh_cache.missing_entities());
        height as f32 / count as f32
    };

    let context = egui::Context::default();
    let mut undo = UndoStack::default();
    undo.mark_saved();
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let frame = |world: &mut redox_ecs::World, entity, undo: &mut UndoStack, events| {
        let mut widgets: Option<PreviewWidgets> = None;
        let mut output = context.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, entity, undo);
        });
        output.textures_delta.clear();
        widgets.unwrap()
    };
    let pointer = |pos, pressed| egui::Event::PointerButton {
        pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
    };
    let click = |world: &mut redox_ecs::World, entity, undo: &mut UndoStack, pos| {
        frame(world, entity, undo, vec![egui::Event::PointerMoved(pos), pointer(pos, true)]);
        frame(world, entity, undo, vec![pointer(pos, false)])
    };
    let frame_ui = frame(&mut world, first, &mut undo, vec![]);
    let rest = pose(item, &world);
    let started = click(&mut world, first, &mut undo, frame_ui.transport.rect.center());
    assert!(world.get_component::<SkinPreviewTransport>(first).unwrap().playing);
    advance_previews(&mut world, 0.5);
    let played = pose(item, &world);
    assert_eq!(pose(other, &world), rest, "unselected instance did not move");
    click(&mut world, first, &mut undo, started.transport.rect.center());
    advance_previews(&mut world, 0.25);
    let paused = pose(item, &world);
    assert_eq!(played, paused);
    assert!(!undo.is_dirty());

    let ui = frame(&mut world, first, &mut undo, vec![]);
    let ui = click(&mut world, first, &mut undo, ui.looping.rect.center());
    let ui = click(&mut world, first, &mut undo, ui.transport.rect.center());
    advance_previews(&mut world, 0.75);
    let looped = pose(item, &world);
    assert!((world.get_component::<SkinPreviewTransport>(first).unwrap().time - 0.25).abs() < 1e-6);
    let ui = click(&mut world, first, &mut undo, ui.looping.rect.center());
    advance_previews(&mut world, 1.0);
    let ended = pose(item, &world);
    assert!(!world.get_component::<SkinPreviewTransport>(first).unwrap().playing);
    let ui = click(&mut world, first, &mut undo, ui.transport.rect.center());
    advance_previews(&mut world, 0.1);
    let scrub = egui::pos2(ui.timeline.rect.left() + 70.0, ui.timeline.rect.center().y);
    frame(&mut world, first, &mut undo, vec![egui::Event::PointerMoved(scrub), pointer(scrub, true)]);
    assert!(!world.get_component::<SkinPreviewTransport>(first).unwrap().playing);
    assert!(!undo.is_dirty(), "drag previews, but does not commit before release");
    let ui = frame(&mut world, first, &mut undo, vec![pointer(scrub, false)]);
    let scrubbed = pose(item, &world);
    advance_previews(&mut world, 0.5);
    assert_eq!(pose(item, &world), scrubbed);
    assert!(undo.is_dirty());
    assert_eq!(undo.entries().len(), 1, "one undo entry per scrub");
    assert!(undo.undo(&mut world, &registry));
    assert!(!undo.is_dirty());
    assert_eq!(pose(item, &world), rest);

    click(&mut world, first, &mut undo, ui.clips.rect.center());
    let ui = frame(&mut world, first, &mut undo, vec![]);
    let drop_row = ui.clip_rows.iter().find(|(name, _)| name == "Drop").unwrap().1.center();
    click(&mut world, first, &mut undo, drop_row);
    assert_eq!(world.get_component::<SceneAnimationPreview>(first).unwrap().clip, "Drop");
    assert_eq!(undo.entries().len(), 1);
    // Allow egui's closing combo popup to leave the hit-test frame.
    let ui = frame(&mut world, first, &mut undo, vec![]);
    click(&mut world, first, &mut undo, ui.transport.rect.center());
    assert!(world.get_component::<SkinPreviewTransport>(first).unwrap().playing);
    let other_ui = frame(&mut world, second, &mut undo, vec![]);
    click(&mut world, second, &mut undo, other_ui.transport.rect.center());
    assert!(world.get_component::<SkinPreviewTransport>(second).unwrap().playing);
    advance_previews(&mut world, 0.5);
    let dropped = pose(item, &world);
    let other_lifted = pose(other, &world);
    assert!(dropped > rest + 7.0 && other_lifted < rest - 7.0,
        "rest={rest}, Drop={dropped}, other Lift={other_lifted}");
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(pose(item, &world), rest);
    assert_eq!(pose(other, &world), other_lifted);
    assert!(!undo.is_dirty());
    eprintln!("RedOx rest/play/pause/loop/end/scrub/Drop/other Lift Y: {rest}/{played}/{paused}/{looped}/{ended}/{scrubbed}/{dropped}/{other_lifted}");
    assert!(played < rest - 7.0 && looped > played && ended < played);
    assert!(pollster::block_on(scope.pop()).is_none(), "GPU validation clean");
    let _ = std::fs::remove_file(screenshot);
}

#[test]
fn authored_x_track_real_inspector_undo_reopen_and_render() {
    use redox_editor_core::{GuidResolver, UndoStack, translation_track::{TranslationXPreview, TranslationXTrack}};
    use redox_editor_ui::translation_track::{TrackWidgets, advance_previews, show};
    let mut world = redox_ecs::World::new();
    let entity = world.spawn();
    world.add_component(entity, Transform { translation: Vec3::new(0.75, 0.3, 0.0), ..Transform::IDENTITY });
    let guid = GuidResolver::ensure(&mut world, entity);
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let context = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, events| {
        let mut widgets = TrackWidgets::default();
        let mut output = context.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, entity, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let pointer = |pos, pressed| egui::Event::PointerButton {
        pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, rect: egui::Rect| {
        let pos = rect.center();
        frame(world, undo, vec![egui::Event::PointerMoved(pos), pointer(pos, true)]);
        frame(world, undo, vec![pointer(pos, false)]);
        frame(world, undo, vec![])
    };
    let number = |world: &mut redox_ecs::World, undo: &mut UndoStack, rect, text: &str| {
        click(world, undo, rect);
        let key = |key, modifiers| egui::Event::Key {
            key, physical_key: None, pressed: true, repeat: false, modifiers,
        };
        frame(world, undo, vec![key(egui::Key::A, egui::Modifiers::COMMAND), egui::Event::Text(text.into())]);
        frame(world, undo, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        frame(world, undo, vec![])
    };
    let widgets = frame(&mut world, &mut undo, vec![]);
    let widgets = click(&mut world, &mut undo, widgets.create.unwrap());
    let widgets = click(&mut world, &mut undo, widgets.apply.unwrap());
    let widgets = click(&mut world, &mut undo, widgets.new_key.unwrap());
    let widgets = number(&mut world, &mut undo, widgets.time.unwrap(), "1");
    let widgets = number(&mut world, &mut undo, widgets.x.unwrap(), "-0.75");
    let widgets = click(&mut world, &mut undo, widgets.apply.unwrap());
    assert_eq!(world.get_component::<TranslationXTrack>(entity).unwrap().keys(),
        &[(0.0, 0.75), (1.0, -0.75)]);
    let widgets = number(&mut world, &mut undo, widgets.time.unwrap(), "0.5");
    let widgets = click(&mut world, &mut undo, widgets.apply.unwrap());
    assert_eq!(world.get_component::<TranslationXTrack>(entity).unwrap().keys()[1].0, 0.5);
    click(&mut world, &mut undo, widgets.delete.unwrap());
    assert_eq!(world.get_component::<TranslationXTrack>(entity).unwrap().keys().len(), 1);
    assert_eq!(undo.entries().len(), 5);
    assert!(undo.undo(&mut world, &registry));
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(entity).unwrap().keys()[1].0, 1.0);
    assert!(undo.redo(&mut world, &registry));
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(entity).unwrap().keys().len(), 1);
    assert!(undo.undo(&mut world, &registry));
    undo.mark_saved();
    let widgets = frame(&mut world, &mut undo, vec![]);
    let marker = widgets.markers[1].center();
    let collision = widgets.markers[0].center();
    let (left, right) = widgets.lane_scale.unwrap();
    let target = egui::pos2(left + (right-left)*0.75, marker.y);
    let at = |world: &redox_ecs::World| world.get_component::<TranslationXTrack>(entity).unwrap().keys()[1].0;
    let fixed = |world: &redox_ecs::World| world.get_component::<TranslationXTrack>(entity).unwrap().sample(0.625).unwrap();
    let entries = undo.entries().len();
    assert_eq!(fixed(&world), -0.75);

    let drag_to = |world: &mut redox_ecs::World, undo: &mut UndoStack, target| {
        let start = frame(world, undo, vec![]).markers[1].center();
        frame(world, undo, vec![egui::Event::PointerMoved(start), pointer(start, true)]);
        frame(world, undo, vec![egui::Event::PointerMoved(target)]);
        assert_eq!(at(world), 0.5);
        assert!(!undo.is_dirty(), "drag preview must not modify the scene");
    };
    drag_to(&mut world, &mut undo, collision);
    frame(&mut world, &mut undo, vec![pointer(collision, false)]);
    assert_eq!(at(&world), 0.5, "dropping on a key must never overwrite it");
    assert_eq!(undo.entries().len(), entries);
    assert!(!undo.is_dirty());

    drag_to(&mut world, &mut undo, target);
    let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None,
        pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    frame(&mut world, &mut undo, vec![esc]);
    frame(&mut world, &mut undo, vec![pointer(target, false)]);
    assert_eq!(at(&world), 0.5, "Escape cancels an active drag");
    assert_eq!(undo.entries().len(), entries);

    drag_to(&mut world, &mut undo, target);
    frame(&mut world, &mut undo, vec![pointer(target, false)]);
    assert_eq!(at(&world), 0.75);
    assert_eq!(fixed(&world), -0.5);
    assert_eq!(undo.entries().len(), entries + 1);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(at(&world), 0.5);
    assert!(!undo.is_dirty());
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(at(&world), 0.75);
    undo.mark_saved();

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.3, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox_x_track_{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World, actor: redox_ecs::Entity| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, Some(actor.id()), ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };
    let rest = paint(&world, entity);
    let widgets = frame(&mut world, &mut undo, vec![]);
    let widgets = click(&mut world, &mut undo, widgets.preview.unwrap());
    let mut slider = widgets.scrub.unwrap();
    slider.max.x = slider.min.x + 62.0;
    slider.min.x = slider.max.x - 1.0;
    click(&mut world, &mut undo, slider);
    let time = world.get_component::<TranslationXPreview>(entity).unwrap().time;
    assert!((0.5..0.75).contains(&time), "scrub between both positions; time={time}");
    let posed = paint(&world, entity);
    assert_ne!(posed, rest);
    let x = crate::render_entities::collect_editor_viewport_draws(&world)[0].transform.translation.x;
    assert!(x > -0.75 && x < 0.75);
    assert!(undo.undo(&mut world, &registry));
    let before_move = paint(&world, entity);
    assert_ne!(before_move, posed, "same playhead must paint a different pose after moving the key");
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(paint(&world, entity), posed);
    assert_eq!(world.get_component::<Transform>(entity).unwrap().translation.x, 0.75);
    assert!(!undo.is_dirty());

    let widget = frame(&mut world, &mut undo, vec![]);
    let edits = undo.entries().len();
    let widget = number(&mut world, &mut undo, widget.duration.unwrap(), "0.5");
    let widget = click(&mut world, &mut undo, widget.apply_duration.unwrap());
    let length = |world: &redox_ecs::World| world.get_component::<TranslationXTrack>(entity).unwrap().duration();
    let playhead = |world: &redox_ecs::World| *world.get_component::<TranslationXPreview>(entity).unwrap();
    assert_eq!(length(&world), 1.0, "shortening must not delete the .75 key");
    assert_eq!(undo.entries().len(), edits);
    assert!(!undo.is_dirty());

    let widget = number(&mut world, &mut undo, widget.duration.unwrap(), "1.25");
    click(&mut world, &mut undo, widget.apply_duration.unwrap());
    assert_eq!(length(&world), 1.25);
    assert_eq!(undo.entries().len(), edits + 1);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(length(&world), 1.0);
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(length(&world), 1.25);
    undo.mark_saved();

    // Start the preview from zero using only real Inspector controls.
    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, widget.preview.unwrap());
    let widget = click(&mut world, &mut undo, widget.preview.unwrap());
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    advance_previews(&mut world, 0.125);
    let at_eighth = paint(&world, entity);
    assert_ne!(at_eighth, rest);
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    advance_previews(&mut world, 0.5);
    assert_eq!(playhead(&world).time, 0.125);
    assert_eq!(paint(&world, entity), at_eighth);
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    advance_previews(&mut world, 1.0);
    assert_eq!(playhead(&world).time, 1.125);
    let held = paint(&world, entity);
    advance_previews(&mut world, 0.25);
    assert_eq!(playhead(&world).time, 1.25);
    assert!(!playhead(&world).playing);
    assert_eq!(paint(&world, entity), held, "non-looping holds the final key at the end");

    let widget = click(&mut world, &mut undo, widget.looping.unwrap());
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    assert_eq!(playhead(&world).time, 0.0, "restart at the end rewinds");
    advance_previews(&mut world, 1.125);
    assert_eq!(paint(&world, entity), held);
    advance_previews(&mut world, 0.25);
    assert_eq!(playhead(&world).time, 0.125, "loop wraps across the authored duration");
    assert_eq!(paint(&world, entity), at_eighth);
    let scrub = widget.scrub.unwrap();
    let scrub_pos = egui::pos2(scrub.left() + 62.0, scrub.center().y);
    frame(&mut world, &mut undo, vec![egui::Event::PointerMoved(scrub_pos), pointer(scrub_pos, true)]);
    frame(&mut world, &mut undo, vec![pointer(scrub_pos, false)]);
    assert!(!playhead(&world).playing, "scrub pauses loop playback");
    assert!(!undo.is_dirty());
    assert_eq!(undo.entries().len(), edits + 1);

    let saved = scratch.join("authored.scene.ron");
    redox_editor_scene::SceneDocument::new("Authored X").save_as(&saved, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor).unwrap().keys(),
        &[(0.0, 0.75), (0.75, -0.75)]);
    assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
    assert_eq!(paint(&reopened, actor), rest);
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor).unwrap().duration(), 1.25);
    let mut restarted = TranslationXPreview::new(1.25);
    restarted.scrub(time);
    reopened.add_component(actor, restarted);
    assert_eq!(paint(&reopened, actor), posed);
    eprintln!("Authored duration 1.25; safe rejection of .5, one Undo, Pause holds .125, non-loop 1.25, loop 1.125 + .25 -> .125; transient transport absent after reopen");
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Authored X: blocked collision and Escape clean; one visual drag Undo; held/moved poses differ at the same scrub time; reopen restores exact keys/GUID and posed GPU frame; fixed t=0.625 gives X -0.75 -> -0.50");
}

#[test]
fn preview_environment_is_identical_in_two_process_working_directories() {
    use redox_editor_core::{project::{ProjectContext, ViewportLighting}, project_template::ProjectTemplate};
    use std::{fs, path::PathBuf, process::Command};
    const FIXTURE: &str = "REDOX_PREVIEW_ENVIRONMENT_TEST_FIXTURE";
    const TEST: &str = "render_host::vg_tests::preview_environment_is_identical_in_two_process_working_directories";
    if let Some(root) = std::env::var_os(FIXTURE) {
        let root = PathBuf::from(root);
        let cwd = std::env::current_dir().unwrap();
        let tag = cwd.file_name().unwrap().to_str().unwrap();
        assert_eq!(cwd.join("assets/foxrun/sky.hdr").is_file(), tag == "decoy-cwd");
        let project_path = root.join("project");
        let load = |name| ProjectContext::open_read_only(root.join(name)).unwrap();
        let project = load("project");
        let hdr_project = load("explicit");
        let missing_project = load("missing");
        let neutral_project = load("neutral");
        let legacy_project = load("legacy");
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("parent verified test GPU availability");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: engine_required_features(&adapter),
            required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
            ..Default::default()
        })).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
        let camera = EditorCamera { eye: Vec3::new(0.0, 0.6, 4.0), pitch: 0.0,
            viewport_size: (96, 96), ..Default::default() };
        let draw = ViewportDrawItem {
            editor_world: None,
            editor_material_graph: None,
            entity_id: 1, transform: Transform::IDENTITY, mesh_path: None, mesh_ref: None,
            material_overrides: Default::default(),
        };
        let mut sample = |label: &str, project: &ProjectContext, dummy: bool| {
            host.preview_lighting = project.manifest().viewport_lighting.clone();
            host.render(&camera, std::slice::from_ref(&draw), None, ViewportShading::Lit,
                Some(&project.root().join(&project.manifest().assets_root)), Some(project.root()), None);
            assert_eq!(host.renderer.as_ref().unwrap().ibl_resource.is_dummy(), dummy, "{label}");
            let path = root.join(format!("{tag}-{label}.png"));
            host.screenshot_to_png(&path).unwrap();
            image::open(path).unwrap().to_rgba8()
        };
        assert_eq!(project.root(), project_path);
        let neutral = sample("neutral", &project, true);
        let hdr = sample("hdr", &hdr_project, false);
        assert_ne!(neutral, hdr, "explicit HDR must change real viewport pixels");
        assert_eq!(neutral, sample("missing", &missing_project, true),
            "missing explicit HDR must not reuse old project or auto-discovered HDR");
        assert_ne!(neutral, sample("legacy", &legacy_project, false));
        assert_eq!(neutral, sample("forced-neutral", &neutral_project, true));
        assert_eq!(neutral, sample("back", &project, true));
        assert!(pollster::block_on(scope.pop()).is_none());
        eprintln!("{tag}: neutral, configured/missing HDR, legacy HDR, forced neutral, switch back");
        return;
    }
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    if pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).is_err() {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    }
    drop(instance);
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let scratch = std::env::temp_dir().join(format!("redox-preview-{nonce}"));
    let clean = scratch.join("clean-cwd");
    let decoy = scratch.join("decoy-cwd");
    fs::create_dir_all(&clean).unwrap();
    fs::create_dir_all(decoy.join("assets/foxrun")).unwrap();
    let mut hdr = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 4\n".to_vec();
    for _ in 0..8 { hdr.extend_from_slice(&[200, 30, 20, 130]); }
    fs::write(decoy.join("assets/foxrun/sky.hdr"), &hdr).unwrap();
    for (name, policy) in [
        ("project", ViewportLighting::Project),
        ("explicit", ViewportLighting::Hdr("assets/studio.hdr".into())),
        ("missing", ViewportLighting::Hdr("assets/missing.hdr".into())),
        ("legacy", ViewportLighting::Project),
        ("neutral", ViewportLighting::Neutral),
    ] {
        let mut project = ProjectContext::create(scratch.join(name), name, ProjectTemplate::Empty).unwrap();
        project.manifest_mut().viewport_lighting = policy;
        if name == "legacy" {
            fs::create_dir(scratch.join("legacy/library")).unwrap();
            project.manifest_mut().assets_root = "library".into();
        }
        project.save_manifest().unwrap();
    }
    fs::write(scratch.join("explicit/assets/studio.hdr"), &hdr).unwrap();
    for name in ["missing", "legacy", "neutral"] {
        fs::write(scratch.join(name).join("assets/sky.hdr"), &hdr).unwrap();
    }
    for cwd in [clean, decoy] {
        let output = Command::new(std::env::current_exe().unwrap()).args(["--exact", TEST, "--nocapture"])
            .current_dir(cwd).env(FIXTURE, &scratch).output().unwrap();
        assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr));
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    for label in ["neutral", "hdr", "missing", "legacy", "forced-neutral", "back"] {
        let image = |tag| image::open(scratch.join(format!("{tag}-{label}.png"))).unwrap().to_rgba8();
        assert_eq!(image("clean-cwd"), image("decoy-cwd"), "{label}: CWD must not affect pixels");
    }
    fs::remove_dir_all(scratch).unwrap();
    eprintln!("six 96x96 RGBA frame pairs identical across separate clean/decoy CWD launches");
}

#[test]
fn authored_xyz_lanes_align_keys_and_reopen_legacy_xy_guid() {
    use redox_editor_core::{GuidResolver, UndoStack, translation_track::{
        TranslationAxis::{X, Y, Z}, TranslationPasteError, TranslationXPreview, TranslationXTrack,
    }};
    use redox_editor_ui::translation_track::{TrackWidgets, advance_previews, show};

    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut source = redox_ecs::World::new();
    let actor = source.spawn();
    let base = Transform { translation: Vec3::new(0.75, 0.25, 0.0), ..Transform::IDENTITY };
    source.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut source, actor);
    let mut legacy_x = TranslationXTrack::default();
    assert!(legacy_x.set_duration(1.25));
    assert!(legacy_x.set_key(None, 0.0, 0.75));
    assert!(legacy_x.set_key(None, 0.75, -0.75));
    source.add_component(actor, legacy_x.clone());
    let scratch = std::env::temp_dir().join(format!("redox_xy_track_{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let saved = scratch.join("legacy.scene.ron");
    redox_editor_scene::SceneDocument::new("Legacy X").save_as(&saved, &registry, &mut source).unwrap();
    let old_text = std::fs::read_to_string(&saved).unwrap();
    assert!(old_text.contains("TranslationXTrack") && !old_text.contains("y_keys"));

    let mut world = redox_ecs::World::new();
    let (mut document, _) = redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut world, &scratch).unwrap();
    let actor = GuidResolver::resolve(&world, guid).unwrap();
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&legacy_x));
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), old_text, "legacy open is read only");
    let context = egui::Context::default();
    let mut undo = UndoStack::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, events: Vec<egui::Event>| {
        let mut widgets = TrackWidgets::default();
        let mut output = context.run_ui(egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520.0, 720.0))),
            ..Default::default()
        }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let pointer = |pos, pressed| egui::Event::PointerButton {
        pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, rect: egui::Rect| {
        let pos = rect.center();
        frame(world, undo, vec![egui::Event::PointerMoved(pos), pointer(pos, true)]);
        frame(world, undo, vec![pointer(pos, false)]);
        frame(world, undo, vec![])
    };
    let number = |world: &mut redox_ecs::World, undo: &mut UndoStack, rect, text: &str| {
        click(world, undo, rect);
        let key = |key, modifiers| egui::Event::Key {
            key, physical_key: None, pressed: true, repeat: false, modifiers,
        };
        frame(world, undo, vec![key(egui::Key::A, egui::Modifiers::COMMAND), egui::Event::Text(text.into())]);
        frame(world, undo, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        frame(world, undo, vec![])
    };
    let widget = frame(&mut world, &mut undo, vec![]);
    assert_eq!(widget.markers.len(), 2);
    let widget = click(&mut world, &mut undo, widget.axes[1].unwrap());
    assert!(widget.markers.is_empty());
    assert!(!undo.is_dirty(), "channel selection is not an edit");
    let widget = click(&mut world, &mut undo, widget.apply.unwrap());
    let widget = click(&mut world, &mut undo, widget.new_key.unwrap());
    let widget = number(&mut world, &mut undo, widget.time.unwrap(), "0.5");
    let widget = number(&mut world, &mut undo, widget.x.unwrap(), "1.25");
    let widget = click(&mut world, &mut undo, widget.apply.unwrap());
    assert_eq!(widget.markers.len(), 2);
    assert_eq!(undo.entries().len(), 2, "one transaction per Y key");
    let check = |world: &redox_ecs::World, value| {
        let clip = world.get_component::<TranslationXTrack>(actor).unwrap();
        assert_eq!(clip.keys_for(X), legacy_x.keys());
        assert_eq!(clip.duration(), 1.25);
        assert_eq!(clip.sample_axis(X, 0.375), Some(0.0));
        assert_eq!(clip.sample_axis(Y, 0.375), value);
    };
    check(&world, Some(1.0));
    let widget = click(&mut world, &mut undo, widget.axes[0].unwrap());
    assert_eq!(widget.markers.len(), 2, "X keeps its own key list");
    let widget = click(&mut world, &mut undo, widget.preview.unwrap());
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    advance_previews(&mut world, 0.375);
    click(&mut world, &mut undo, widget.play.unwrap());
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.375);

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.55, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World, actor: redox_ecs::Entity, expected_x, expected_y, expected_z| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        assert_eq!(draws[0].transform.translation, Vec3::new(expected_x, expected_y, expected_z));
        assert_eq!(world.get_component::<Transform>(actor).unwrap().translation, base.translation);
        host.render(&camera, &draws, Some(actor.id()), ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };
    let xy = paint(&world, actor, 0.0, 1.0, 0.0);
    assert!(undo.undo(&mut world, &registry));
    check(&world, Some(0.25));
    let held = paint(&world, actor, 0.0, 0.25, 0.0);
    assert_ne!(held, xy, "X fixed, the independent Y edit must change the painted frame");
    assert!(undo.undo(&mut world, &registry));
    check(&world, None);
    assert_eq!(paint(&world, actor, 0.0, 0.25, 0.0), held, "unkeyed Y retains the base Transform");
    assert!(undo.redo(&mut world, &registry));
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(paint(&world, actor, 0.0, 1.0, 0.0), xy);

    let upgraded = scratch.join("upgraded.scene.ron");
    document.save_as(&upgraded, &registry, &mut world).unwrap();
    let saved_xy = std::fs::read_to_string(&upgraded).unwrap();
    assert!(saved_xy.contains("y_keys") && !saved_xy.contains("z_keys"));
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&upgraded, &registry, &mut reopened, &scratch).unwrap();
    let again = GuidResolver::resolve(&reopened, guid).unwrap();
    let after = reopened.get_component::<TranslationXTrack>(again).unwrap();
    assert_eq!(after, world.get_component::<TranslationXTrack>(actor).unwrap());
    assert!(reopened.get_component::<TranslationXPreview>(again).is_none());
    let mut cue = TranslationXPreview::new(after.duration());
    cue.scrub(0.375);
    reopened.add_component(again, cue);
    assert_eq!(paint(&reopened, again, 0.0, 1.0, 0.0), xy);
    assert_eq!(std::fs::read_to_string(&upgraded).unwrap(), saved_xy);
    let unchanged_xy = world.get_component::<TranslationXTrack>(actor).unwrap().clone();
    assert!(unchanged_xy.keys_for(Z).is_empty());

    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, widget.axes[2].unwrap());
    assert_eq!(widget.lane_markers.each_ref().map(Vec::len), [2, 2, 0]);
    let widget = click(&mut world, &mut undo, widget.apply.unwrap());
    let widget = click(&mut world, &mut undo, widget.new_key.unwrap());
    let widget = number(&mut world, &mut undo, widget.time.unwrap(), "0.75");
    let widget = number(&mut world, &mut undo, widget.x.unwrap(), "1");
    let widget = click(&mut world, &mut undo, widget.apply.unwrap());
    assert_eq!(widget.lane_markers.each_ref().map(Vec::len), [2, 2, 2]);
    assert_eq!(widget.lane_markers[0][1].center().x, widget.lane_markers[2][1].center().x);
    assert!(widget.lane_markers[0][0].center().y < widget.lane_markers[1][0].center().y
        && widget.lane_markers[1][0].center().y < widget.lane_markers[2][0].center().y);
    let old_depth = paint(&world, actor, 0.0, 1.0, 0.5);
    assert_ne!(old_depth, xy, "Z must affect the real projected frame");
    let size = undo.entries().len();
    undo.mark_saved();
    let start = widget.lane_markers[2][1].center();
    let same_axis = widget.lane_markers[2][0].center();
    frame(&mut world, &mut undo, vec![egui::Event::PointerMoved(start), pointer(start, true)]);
    frame(&mut world, &mut undo, vec![egui::Event::PointerMoved(same_axis)]);
    frame(&mut world, &mut undo, vec![pointer(same_axis, false)]);
    assert!(!undo.is_dirty(), "occupied Z key cannot be replaced by snapping");
    assert_eq!(undo.entries().len(), size);

    // Drop slightly off the neighboring Y diamond: snap its time, not its value.
    let align = egui::pos2(widget.lane_markers[1][1].center().x + 3.0, start.y);
    frame(&mut world, &mut undo, vec![egui::Event::PointerMoved(start), pointer(start, true)]);
    frame(&mut world, &mut undo, vec![egui::Event::PointerMoved(align)]);
    assert!(!undo.is_dirty(), "snap ghost is not an edit");
    frame(&mut world, &mut undo, vec![pointer(align, false)]);
    assert_eq!(undo.entries().len(), size + 1);
    let clip = world.get_component::<TranslationXTrack>(actor).unwrap();
    assert_eq!(clip.keys_for(Z), &[(0.0, 0.0), (0.5, 1.0)]);
    assert_eq!(clip.keys_for(X), unchanged_xy.keys_for(X));
    assert_eq!(clip.keys_for(Y), unchanged_xy.keys_for(Y));
    assert_eq!(clip.duration(), 1.25);
    let new_depth = paint(&world, actor, 0.0, 1.0, 0.75);
    assert_ne!(new_depth, old_depth);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(paint(&world, actor, 0.0, 1.0, 0.5), old_depth);
    assert!(!undo.is_dirty());
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(paint(&world, actor, 0.0, 1.0, 0.75), new_depth);

    let xyz = scratch.join("xyz.scene.ron");
    document.save_as(&xyz, &registry, &mut world).unwrap();
    assert!(std::fs::read_to_string(&xyz).unwrap().contains("z_keys"));
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&xyz, &registry, &mut reopened, &scratch).unwrap();
    let restored = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<TranslationXTrack>(restored),
        world.get_component::<TranslationXTrack>(actor));
    assert!(reopened.get_component::<TranslationXPreview>(restored).is_none());
    reopened.add_component(restored, cue);
    assert_eq!(paint(&reopened, restored, 0.0, 1.0, 0.75), new_depth);

    // Check exactly the same requested drop time under two screen scales.
    // The test drives real marker/ruler widgets, not the numerical set_key API.
    let x_for = |widget: &TrackWidgets, position: f32| {
        let (lo, hi) = widget.timeline_range.unwrap();
        let (left, right) = widget.lane_scale.unwrap();
        egui::lerp(left..=right, (position - lo) / (hi - lo))
    };
    let ruler_pos = |widget: &TrackWidgets, position| {
        let ruler = widget.timeline_ruler.unwrap();
        egui::Rect::from_center_size(egui::pos2(x_for(widget, position), ruler.center().y),
            egui::vec2(1.0, 1.0))
    };
    let drop_at = |world: &mut redox_ecs::World, undo: &mut UndoStack, widget: &TrackWidgets, time| {
        let start = widget.lane_markers[2].last().unwrap().center();
        let dest = egui::pos2(x_for(widget, time), start.y);
        frame(world, undo, vec![egui::Event::PointerMoved(start), pointer(start, true)]);
        frame(world, undo, vec![egui::Event::PointerMoved(dest)]);
        assert!(!undo.is_dirty(), "grid drag remains an audition until release");
        frame(world, undo, vec![pointer(dest, false)]);
        dest.x
    };
    let key_2 = |world: &redox_ecs::World|
        world.get_component::<TranslationXTrack>(actor).unwrap().keys_for(Z)[1].0;
    undo.mark_saved();
    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, widget.grid_choices[2].unwrap());
    assert_eq!(widget.timeline_range, Some((0.0, 1.25)));
    let widget = click(&mut world, &mut undo, ruler_pos(&widget, 0.53));
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.5);
    assert!(!undo.is_dirty(), "ruler and grid are session-only");
    let history = undo.entries().len();
    let one_x = drop_at(&mut world, &mut undo, &widget, 0.68);
    assert_eq!(key_2(&world), 0.75);
    assert_eq!(undo.entries().len(), history + 1);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(key_2(&world), 0.5);

    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, widget.zoom_in.unwrap());
    assert_eq!(widget.timeline_range, Some((0.1875, 0.8125)));
    assert_eq!(widget.lane_markers[2].len(), 1, "the zero key is outside the visible window, not deleted");
    assert!(widget.pan.is_some());
    let widget = click(&mut world, &mut undo, ruler_pos(&widget, 0.53));
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.5);
    let two_x = drop_at(&mut world, &mut undo, &widget, 0.68);
    assert!((one_x - two_x).abs() > 5.0, "same target time uses different screen coordinates");
    assert_eq!(key_2(&world), 0.75);
    assert_eq!(undo.entries().len(), history + 1);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(key_2(&world), 0.5);
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(key_2(&world), 0.75);
    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, widget.grid_choices[0].unwrap());
    click(&mut world, &mut undo, ruler_pos(&widget, 0.375));
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.375);
    assert_eq!(paint(&world, actor, 0.0, 1.0, 0.5), old_depth);

    let zoomed_save = scratch.join("grid-xyz.scene.ron");
    document.save_as(&zoomed_save, &registry, &mut world).unwrap();
    let mut again = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&zoomed_save, &registry, &mut again, &scratch).unwrap();
    let zoomed_actor = GuidResolver::resolve(&again, guid).unwrap();
    let clip = again.get_component::<TranslationXTrack>(zoomed_actor).unwrap();
    assert_eq!(clip.keys_for(Z), &[(0.0, 0.0), (0.75, 1.0)]);
    assert_eq!(clip.keys_for(X), unchanged_xy.keys_for(X));
    assert_eq!(clip.keys_for(Y), unchanged_xy.keys_for(Y));
    assert!(again.get_component::<TranslationXPreview>(zoomed_actor).is_none());
    again.add_component(zoomed_actor, cue);
    assert_eq!(paint(&again, zoomed_actor, 0.0, 1.0, 0.5), old_depth);
    eprintln!("Grid .25: ruler .53->.5 and Z drop .68->.75 at 1x/2x (screen x {one_x:.1}/{two_x:.1}); Undo/reopen preserve frame and other channels");
    // Two actual Shift-clicks (ordinary first click, then Shift-add) select
    // disjoint tracks. X at 0 and Y at .5 move by exactly one shared offset.
    let shift_click = |world: &mut redox_ecs::World, undo: &mut UndoStack, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary,
            pressed, modifiers: egui::Modifiers::SHIFT };
        frame(world, undo, vec![egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, vec![event(false)]);
        frame(world, undo, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)])
    };
    let choose = |world: &mut redox_ecs::World, undo: &mut UndoStack, layout: &TrackWidgets| {
        click(world, undo, layout.lane_markers[0][0]);
        let chosen = shift_click(world, undo, *layout.lane_markers[1].last().unwrap());
        assert_eq!(chosen.selected_key_count, 2);
        chosen
    };
    let group_clip = world.get_component::<TranslationXTrack>(actor).unwrap().clone();
    undo.mark_saved();
    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, widget.zoom_out.unwrap());
    let widget = click(&mut world, &mut undo, widget.grid_choices[2].unwrap());
    let widget = choose(&mut world, &mut undo, &widget);
    let entries = undo.entries().len();
    let drag_group = |world: &mut redox_ecs::World, undo: &mut UndoStack,
                      widget: &TrackWidgets, axis: usize, target, escape| {
        let start = if axis == 0 { widget.lane_markers[0][0].center() }
            else { widget.lane_markers[1].last().unwrap().center() };
        let dest = egui::pos2(x_for(widget, target), start.y);
        frame(world, undo, vec![egui::Event::PointerMoved(start), pointer(start, true)]);
        frame(world, undo, vec![egui::Event::PointerMoved(dest)]);
        assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&group_clip));
        assert!(!undo.is_dirty(), "group preview cannot dirty the scene");
        if escape {
            frame(world, undo, vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None,
                pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        }
        frame(world, undo, vec![pointer(dest, false)]);
        dest.x
    };
    // Y .5->1.25 is vacant in Y, but the paired X 0->.75 hits another X key.
    drag_group(&mut world, &mut undo, &widget, 1, 1.25, false);
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&group_clip));
    assert_eq!(undo.entries().len(), entries);
    assert!(!undo.is_dirty());
    let widget = frame(&mut world, &mut undo, vec![]);
    assert_eq!(widget.selected_key_count, 2);
    drag_group(&mut world, &mut undo, &widget, 0, 0.29, true);
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&group_clip));
    assert_eq!(undo.entries().len(), entries);
    assert!(!undo.is_dirty());

    let widget = frame(&mut world, &mut undo, vec![]);
    let first = drag_group(&mut world, &mut undo, &widget, 0, 0.29, false);
    let moved = world.get_component::<TranslationXTrack>(actor).unwrap().clone();
    assert_eq!(moved.keys_for(X), &[(0.25, 0.75), (0.75, -0.75)]);
    assert_eq!(moved.keys_for(Y), &[(0.0, 0.25), (0.75, 1.25)]);
    assert_eq!(moved.keys_for(Z), group_clip.keys_for(Z));
    assert_eq!(undo.entries().len(), entries + 1);
    let moved_frame = paint(&world, actor, 0.375, 0.75, 0.5);
    assert_ne!(moved_frame, old_depth);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&group_clip));
    assert!(!undo.is_dirty());

    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, ruler_pos(&widget, 0.25));
    let widget = click(&mut world, &mut undo, widget.zoom_in.unwrap());
    assert_eq!(widget.timeline_range, Some((0.0, 0.625)));
    let widget = choose(&mut world, &mut undo, &widget);
    let second = drag_group(&mut world, &mut undo, &widget, 0, 0.29, false);
    assert!((first - second).abs() > 5.0);
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&moved));
    assert_eq!(undo.entries().len(), entries + 1);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&group_clip));
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&moved));

    let group_save = scratch.join("group-xyz.scene.ron");
    document.save_as(&group_save, &registry, &mut world).unwrap();
    let mut group_world = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&group_save, &registry, &mut group_world, &scratch).unwrap();
    let group_actor = GuidResolver::resolve(&group_world, guid).unwrap();
    assert_eq!(group_world.get_component::<TranslationXTrack>(group_actor), Some(&moved));
    group_world.add_component(group_actor, cue);
    assert_eq!(paint(&group_world, group_actor, 0.375, 0.75, 0.5), moved_frame);
    eprintln!("X/Y group +.25 at 1x/2x (screen x {first:.1}/{second:.1}); non-anchor collision and Escape rejected; one Undo/Redo and reopen preserve physical pose");
    // Return to the unshifted group and make a real marquee at 2x.
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&group_clip));
    undo.mark_saved();
    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, ruler_pos(&widget, 0.5));
    let widget = click(&mut world, &mut undo, widget.zoom_out.unwrap());
    let widget = click(&mut world, &mut undo, widget.zoom_in.unwrap());
    assert_eq!(widget.timeline_range, Some((0.1875, 0.8125)));
    assert_eq!(widget.lane_markers.each_ref().map(Vec::len), [1, 1, 1]);
    let ui_box = |world: &mut redox_ecs::World, undo: &mut UndoStack, from, to, add, abort| {
        let modifiers = if add { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers,
        };
        frame(world, undo, vec![egui::Event::ModifiersChanged(modifiers),
            egui::Event::PointerMoved(from), button(from, true)]);
        frame(world, undo, vec![egui::Event::PointerMoved(to)]);
        if abort {
            frame(world, undo, vec![egui::Event::Key { key: egui::Key::Escape,
                physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        }
        frame(world, undo, vec![button(to, false)]);
        frame(world, undo, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)])
    };
    let entries = undo.entries().len();
    let area = widget.lane_block.unwrap();
    let x_lane = widget.lane_markers[0][0].center().y;
    let y_lane = widget.lane_markers[1][0].center().y;
    let z_lane = widget.lane_markers[2][0].center().y;
    let right = area.right() - 2.0;
    let left = area.left() - 18.0; // drag ends outside the timeline
    let widget = ui_box(&mut world, &mut undo, egui::pos2(right, x_lane-10.0),
        egui::pos2(left, y_lane+9.0), false, false);
    assert_eq!(widget.selected_atoms, vec![(X,0.75),(Y,0.5)], "zero keys hidden by zoom are not selected");
    let widget = ui_box(&mut world, &mut undo, egui::pos2(right, z_lane-10.0),
        egui::pos2(left, z_lane+9.0), true, false);
    assert_eq!(widget.selected_atoms, vec![(X,0.75),(Y,0.5),(Z,0.75)]);
    let widget = ui_box(&mut world, &mut undo, egui::pos2(right, z_lane-10.0),
        egui::pos2(left, z_lane+9.0), false, true);
    assert_eq!(widget.selected_key_count, 3, "Escape aborts an active marquee, keeping the prior selection");
    let escape = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true,
        repeat: false, modifiers: egui::Modifiers::NONE };
    let widget = frame(&mut world, &mut undo, vec![escape]);
    assert_eq!(widget.selected_key_count, 0, "idle Escape clears selection");
    let widget = ui_box(&mut world, &mut undo, egui::pos2(right, z_lane-10.0),
        egui::pos2(left, z_lane+9.0), false, false);
    assert_eq!(widget.selected_atoms, vec![(Z,0.75)], "plain marquee replaces previous selection");
    let widget = click(&mut world, &mut undo, widget.clear_selection.unwrap());
    assert_eq!(widget.selected_key_count, 0);
    assert_eq!(undo.entries().len(), entries);
    assert!(!undo.is_dirty());

    let widget = click(&mut world, &mut undo, widget.zoom_out.unwrap());
    let widget = click(&mut world, &mut undo, widget.lane_markers[0][0]);
    let widget = shift_click(&mut world, &mut undo, *widget.lane_markers[1].last().unwrap());
    assert_eq!(widget.selected_atoms, vec![(X,0.0),(Y,0.5)]);
    let widget = click(&mut world, &mut undo, widget.zoom_in.unwrap());
    assert_eq!(widget.timeline_range, Some((0.1875, 0.8125)));
    assert_eq!(widget.selected_atoms, vec![(Y,0.5)], "existing hidden member cannot remain implicitly draggable");
    let area = widget.lane_block.unwrap();
    let blank = egui::Rect::from_center_size(egui::pos2(area.left()+3.0, area.top()+2.0), egui::vec2(1.0,1.0));
    let widget = click(&mut world, &mut undo, blank);
    assert_eq!(widget.selected_key_count,0);
    assert_eq!(undo.entries().len(), entries);
    assert!(!undo.is_dirty());

    let widget = click(&mut world, &mut undo, widget.zoom_out.unwrap());
    let area = widget.lane_block.unwrap();
    let x_first = widget.lane_markers[0][0].center();
    let y_first = widget.lane_markers[1][0].center();
    let widget = ui_box(&mut world, &mut undo, egui::pos2(x_first.x+32.0,x_first.y-10.0),
        egui::pos2(area.left()+2.0,y_first.y+9.0), false, false);
    assert_eq!(widget.selected_atoms, vec![(X,0.0),(Y,0.0)]);
    drag_group(&mut world, &mut undo, &widget, 0, 0.29, false);
    assert_eq!(undo.entries().len(), entries + 1);
    let box_moved = world.get_component::<TranslationXTrack>(actor).unwrap().clone();
    assert_eq!(box_moved.keys_for(X), &[(0.25, 0.75), (0.75, -0.75)]);
    assert_eq!(box_moved.keys_for(Y), &[(0.25, 0.25), (0.5, 1.25)]);
    assert_eq!(box_moved.keys_for(Z), group_clip.keys_for(Z));
    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, widget.grid_choices[0].unwrap());
    click(&mut world, &mut undo, ruler_pos(&widget, 0.375));
    let box_frame = paint(&world, actor, 0.375, 0.75, 0.5);
    assert_ne!(box_frame, old_depth);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&group_clip));
    assert!(undo.redo(&mut world, &registry));
    let box_save = scratch.join("box-xyz.scene.ron");
    document.save_as(&box_save, &registry, &mut world).unwrap();
    let mut box_world = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&box_save, &registry, &mut box_world, &scratch).unwrap();
    let box_actor = GuidResolver::resolve(&box_world, guid).unwrap();
    assert_eq!(box_world.get_component::<TranslationXTrack>(box_actor), Some(&box_moved));
    box_world.add_component(box_actor, cue);
    assert_eq!(paint(&box_world, box_actor, 0.375, 0.75, 0.5), box_frame);
    eprintln!("Marquee at 2x selects only visible X/Y; Shift adds Z, Escape/clear/replace are clean. Box-selected X/Y zero keys move +.25 in one Undo; reopen repeats frame");
    // Copy an intentionally staggered XYZ selection. Earliest is Z@0,
    // followed by X@.25 and Y@.50. Pasting must keep this order in time.
    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, widget.lane_markers[2][0]);
    let widget = shift_click(&mut world, &mut undo, widget.lane_markers[0][0]);
    let widget = shift_click(&mut world, &mut undo, widget.lane_markers[1][1]);
    assert_eq!(widget.selected_atoms, vec![(Z,0.0),(X,0.25),(Y,0.5)]);
    undo.mark_saved();
    let clipboard_history = undo.entries().len();
    let widget = click(&mut world, &mut undo, widget.copy_keys.unwrap());
    assert_eq!(widget.clipboard_count, 3);
    assert_eq!(undo.entries().len(), clipboard_history);
    assert!(!undo.is_dirty());

    let widget = click(&mut world, &mut undo, widget.grid_choices[2].unwrap());
    let widget = click(&mut world, &mut undo, ruler_pos(&widget, 0.75));
    let widget = click(&mut world, &mut undo, widget.paste_keys.unwrap());
    assert_eq!(widget.paste_error, Some(TranslationPasteError::Occupied));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&box_moved),
        "free X/Y must roll back when a later Z destination is occupied");
    let widget = click(&mut world, &mut undo, ruler_pos(&widget, 1.0));
    let widget = click(&mut world, &mut undo, widget.paste_keys.unwrap());
    assert_eq!(widget.paste_error, Some(TranslationPasteError::OutsideClip));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&box_moved),
        "free endpoint X must roll back when Y would fall past the clip");
    assert_eq!(undo.entries().len(), clipboard_history);
    assert!(!undo.is_dirty());

    let before_paste = paint(&world, actor, -0.75, 1.25, 1.0);
    let widget = click(&mut world, &mut undo, ruler_pos(&widget, 0.5));
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    advance_previews(&mut world, 0.125);
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.625);
    let widget = click(&mut world, &mut undo, widget.paste_keys.unwrap());
    assert!(widget.paste_error.is_none());
    assert_eq!(undo.entries().len(), clipboard_history + 1);
    let with_paste = world.get_component::<TranslationXTrack>(actor).unwrap().clone();
    assert_eq!(with_paste.keys_for(X), &[(0.25,0.75),(0.75,-0.75),(0.875,0.75)]);
    assert_eq!(with_paste.keys_for(Y), &[(0.25,0.25),(0.5,1.25),(1.125,1.25)]);
    assert_eq!(with_paste.keys_for(Z), &[(0.0,0.0),(0.625,0.0),(0.75,1.0)]);
    assert_eq!(with_paste.duration(), 1.25);
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.625,
        "paste uses the precise playhead, even with .25 grid active");
    click(&mut world, &mut undo, ruler_pos(&widget, 1.0));
    let pasted_frame = paint(&world, actor, 0.75, 1.25, 1.0);
    assert_ne!(pasted_frame, before_paste);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&box_moved));
    assert_eq!(paint(&world, actor, -0.75, 1.25, 1.0), before_paste);
    assert!(!undo.is_dirty());
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(paint(&world, actor, 0.75, 1.25, 1.0), pasted_frame);

    let pasted_scene = scratch.join("pasted-xyz.scene.ron");
    document.save_as(&pasted_scene, &registry, &mut world).unwrap();
    let mut pasted_world = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&pasted_scene, &registry, &mut pasted_world, &scratch).unwrap();
    let pasted_actor = GuidResolver::resolve(&pasted_world, guid).unwrap();
    assert_eq!(pasted_world.get_component::<TranslationXTrack>(pasted_actor), Some(&with_paste));
    assert!(pasted_world.get_component::<TranslationXPreview>(pasted_actor).is_none());
    let mut pasted_cue = TranslationXPreview::new(1.25);
    pasted_cue.scrub(1.0);
    pasted_world.add_component(pasted_actor, pasted_cue);
    assert_eq!(paint(&pasted_world, pasted_actor, 0.75, 1.25, 1.0), pasted_frame);
    eprintln!("XYZ clipboard: Copy clean; paste .75 collides in Z, paste 1 exceeds length, both roll back; off-grid .625 inserts Z=.625 X=.875 Y=1.125 in one Undo; exact Vulkan reopen frame");
    // Delete two pasted keys and leave the three-key clipboard unchanged.
    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, *widget.lane_markers[0].last().unwrap());
    let widget = shift_click(&mut world, &mut undo, *widget.lane_markers[1].last().unwrap());
    assert_eq!(widget.selected_atoms, vec![(X,0.875),(Y,1.125)]);
    undo.mark_saved();
    let delete_history = undo.entries().len();
    let widget = click(&mut world, &mut undo, widget.delete_selected.unwrap());
    assert_eq!(undo.entries().len(), delete_history + 1);
    assert_eq!(widget.clipboard_count, 3, "Delete must not copy its two keys");
    let deleted = world.get_component::<TranslationXTrack>(actor).unwrap().clone();
    assert_eq!(deleted.keys_for(X), box_moved.keys_for(X));
    assert_eq!(deleted.keys_for(Y), box_moved.keys_for(Y));
    assert_eq!(deleted.keys_for(Z), with_paste.keys_for(Z));
    let deleted_frame = paint(&world, actor, -0.75, 1.25, 1.0);
    assert_ne!(deleted_frame, pasted_frame);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(paint(&world, actor, 0.75, 1.25, 1.0), pasted_frame);
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(paint(&world, actor, -0.75, 1.25, 1.0), deleted_frame);

    // Probe the actual old buffer using Paste, not just its count. The
    // insertion is undone so this probe does not alter the Cut fixture.
    let widget = frame(&mut world, &mut undo, vec![]);
    let widget = click(&mut world, &mut undo, ruler_pos(&widget, 0.25));
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    advance_previews(&mut world, 0.125);
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    let widget = click(&mut world, &mut undo, widget.paste_keys.unwrap());
    assert!(widget.paste_error.is_none());
    let probed = world.get_component::<TranslationXTrack>(actor).unwrap();
    assert!(probed.keys_for(Z).contains(&(0.375,0.0)));
    assert!(probed.keys_for(X).contains(&(0.625,0.75)));
    assert!(probed.keys_for(Y).contains(&(0.875,1.25)));
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&deleted));
    let widget = frame(&mut world, &mut undo, vec![]);
    click(&mut world, &mut undo, ruler_pos(&widget, 1.0));

    let choose_cut = |world: &mut redox_ecs::World, undo: &mut UndoStack| {
        let widget = frame(world, undo, vec![]);
        let widget = click(world, undo, widget.lane_markers[0][0]);
        let widget = shift_click(world, undo, *widget.lane_markers[1].last().unwrap());
        assert_eq!(widget.selected_atoms, vec![(X,0.25),(Y,0.5)]);
        widget
    };
    let widget = choose_cut(&mut world, &mut undo);
    let cut_history = undo.entries().len();
    let widget = click(&mut world, &mut undo, widget.cut_keys.unwrap());
    assert_eq!(undo.entries().len(), cut_history + 1);
    assert_eq!(widget.clipboard_count, 2, "Cut replaces the clipboard");
    assert_eq!(widget.selected_key_count, 0);
    let cut = world.get_component::<TranslationXTrack>(actor).unwrap().clone();
    assert_eq!(cut.keys_for(X), &[(0.75,-0.75)]);
    assert_eq!(cut.keys_for(Y), &[(0.25,0.25)]);
    assert_eq!(cut.keys_for(Z), deleted.keys_for(Z));
    let cut_frame = paint(&world, actor, -0.75, 0.25, 1.0);
    assert_ne!(cut_frame, deleted_frame);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(paint(&world, actor, -0.75, 1.25, 1.0), deleted_frame);
    choose_cut(&mut world, &mut undo); // these two keys then disappear via Redo
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(paint(&world, actor, -0.75, 0.25, 1.0), cut_frame);
    undo.mark_saved();

    let widget = frame(&mut world, &mut undo, vec![]);
    assert_eq!(widget.selected_key_count, 0, "missing history selection is pruned");
    assert!(!widget.can_remove_selected);
    let widget = click(&mut world, &mut undo, widget.cut_keys.unwrap());
    let widget = click(&mut world, &mut undo, widget.delete_selected.unwrap());
    assert_eq!(widget.clipboard_count, 2);
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&cut));
    assert_eq!(undo.entries().len(), cut_history + 1);
    assert!(!undo.is_dirty());

    // Paste the Cut buffer at an off-grid cursor: the .25 relative interval
    // and both values are proof of what survived the empty/stale attempts.
    let widget = click(&mut world, &mut undo, ruler_pos(&widget, 0.5));
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    advance_previews(&mut world, 0.125);
    let widget = click(&mut world, &mut undo, widget.play.unwrap());
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.625);
    let widget = click(&mut world, &mut undo, widget.paste_keys.unwrap());
    assert!(widget.paste_error.is_none());
    let restored_cut = world.get_component::<TranslationXTrack>(actor).unwrap().clone();
    assert_eq!(restored_cut.keys_for(X), &[(0.625,0.75),(0.75,-0.75)]);
    assert_eq!(restored_cut.keys_for(Y), &[(0.25,0.25),(0.875,1.25)]);
    assert_eq!(restored_cut.keys_for(Z), cut.keys_for(Z));
    assert_eq!(restored_cut.duration(), 1.25);
    click(&mut world, &mut undo, ruler_pos(&widget, 1.0));
    assert_eq!(paint(&world, actor, -0.75, 1.25, 1.0), deleted_frame);

    let cut_scene = scratch.join("cut-xyz.scene.ron");
    document.save_as(&cut_scene, &registry, &mut world).unwrap();
    let mut cut_world = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&cut_scene, &registry, &mut cut_world, &scratch).unwrap();
    let reopened_cut = GuidResolver::resolve(&cut_world, guid).unwrap();
    assert_eq!(cut_world.get_component::<TranslationXTrack>(reopened_cut), Some(&restored_cut));
    assert!(cut_world.get_component::<TranslationXPreview>(reopened_cut).is_none());
    cut_world.add_component(reopened_cut, pasted_cue);
    assert_eq!(paint(&cut_world, reopened_cut, -0.75, 1.25, 1.0), deleted_frame);
    eprintln!("Delete selected X/Y preserves 3-key buffer; Cut creates 2-key buffer, single Undo/Redo each; stale/empty no-op; Cut paste +.25 interval and Vulkan reopen exact");
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(scratch).unwrap();
    eprintln!("X and XY scenes migrated without mutation; three lanes share an aligned ruler; Z .75->.5 snap leaves X/Y intact. @ .375 XYZ (0,1,.5) -> (0,1,.75), exact frame on redo/reopen; same-axis collision clean");
}

#[test]
fn copy_scene_clip_between_actors_without_aliasing_and_reopen() {
    use redox_editor_core::{GuidResolver, UndoStack, translation_track::{TranslationAxis, TranslationXPreview, TranslationXTrack}};
    use redox_editor_ui::translation_track::{TrackWidgets, advance_previews, show};

    let mut world = redox_ecs::World::new();
    let source = world.spawn();
    let target = world.spawn();
    let bases = [Transform { translation: Vec3::new(0.5, 0.6, 0.0), ..Transform::IDENTITY },
                 Transform { translation: Vec3::new(-0.5, -0.6, 0.0), ..Transform::IDENTITY }];
    world.add_component(source, bases[0]);
    world.add_component(target, bases[1]);
    let guids = [GuidResolver::ensure(&mut world, source), GuidResolver::ensure(&mut world, target)];
    let mut clip = TranslationXTrack::default();
    assert!(clip.set_duration(1.25));
    assert!(clip.set_axis_key(TranslationAxis::X, None, 0.0, -0.5));
    assert!(clip.set_axis_key(TranslationAxis::X, None, 1.0, 0.5));
    assert!(clip.set_axis_key(TranslationAxis::Z, None, 0.5, 0.25));
    world.add_component(source, clip.clone());
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = TrackWidgets::default();
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };
    let empty = frame(&mut world, &mut undo, target, vec![]);
    assert!(!empty.can_paste_clip);
    let source_ui = frame(&mut world, &mut undo, source, vec![]);
    let source_ui = click(&mut world, &mut undo, source, source_ui.preview.unwrap());
    let source_ui = click(&mut world, &mut undo, source, source_ui.copy_clip.unwrap());
    assert!(!source_ui.can_paste_clip);
    assert!(!undo.is_dirty());
    assert!(undo.entries().is_empty());
    world.add_component(target, redox_editor_core::markers::Locked);
    let locked = frame(&mut world, &mut undo, target, vec![]);
    assert!(!locked.can_paste_clip);
    click(&mut world, &mut undo, target, locked.paste_clip.unwrap());
    assert!(world.get_component::<TranslationXTrack>(target).is_none());
    assert!(!undo.is_dirty());
    world.remove_component::<redox_editor_core::markers::Locked>(target);
    let target_ui = frame(&mut world, &mut undo, target, vec![]);
    assert!(target_ui.can_paste_clip);
    let target_ui = click(&mut world, &mut undo, target, target_ui.paste_clip.unwrap());
    assert_eq!(world.get_component::<TranslationXTrack>(target), Some(&clip));
    assert!(world.get_component::<TranslationXPreview>(target).is_none());
    assert!(!target_ui.can_paste_clip);
    click(&mut world, &mut undo, target, target_ui.paste_clip.unwrap());
    assert_eq!(undo.entries().len(), 1);
    assert_eq!(world.get_component::<TranslationXTrack>(target), Some(&clip));
    assert!(undo.undo(&mut world, &registry));
    assert!(!undo.is_dirty());
    assert!(world.get_component::<TranslationXTrack>(target).is_none());
    assert_eq!(world.get_component::<TranslationXTrack>(source), Some(&clip));
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(target), Some(&clip));

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-copy-clip-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };
    let play_half = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor| {
        let ui = frame(world, undo, actor, vec![]);
        let ui = click(world, undo, actor, ui.play.unwrap());
        advance_previews(world, 0.5);
        click(world, undo, actor, ui.play.unwrap())
    };
    // Authoring selection/navigation and preview use the ordinary Inspector controls.
    let target_ui = frame(&mut world, &mut undo, target, vec![]);
    click(&mut world, &mut undo, target, target_ui.preview.unwrap());
    play_half(&mut world, &mut undo, source);
    let target_ui = play_half(&mut world, &mut undo, target);
    let both_original = paint(&world);
    let x_axis = target_ui.axes[0].unwrap();
    let target_ui = click(&mut world, &mut undo, target, x_axis);
    let target_ui = click(&mut world, &mut undo, target, target_ui.rows[1]);
    click(&mut world, &mut undo, target, target_ui.delete.unwrap());
    assert_eq!(world.get_component::<TranslationXTrack>(source), Some(&clip));
    let target_edited = world.get_component::<TranslationXTrack>(target).unwrap().clone();
    assert_eq!(target_edited.keys(), &[(0.0, -0.5)]);
    let source_ui = frame(&mut world, &mut undo, source, vec![]);
    let source_ui = click(&mut world, &mut undo, source, source_ui.rows[0]);
    click(&mut world, &mut undo, source, source_ui.delete.unwrap());
    assert_eq!(world.get_component::<TranslationXTrack>(target), Some(&target_edited));
    assert_eq!(world.get_component::<TranslationXTrack>(source).unwrap().keys(), &[(1.0, 0.5)]);
    let pose = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        assert!(draws.iter().any(|d| d.transform.translation == Vec3::new(0.5, 0.6, 0.25)));
        assert!(draws.iter().any(|d| d.transform.translation == Vec3::new(-0.5, -0.6, 0.25)));
    };
    pose(&world);
    let edited_frame = paint(&world);
    assert_ne!(edited_frame, both_original);
    let saved = scratch.join("clips.scene.ron");
    redox_editor_scene::SceneDocument::new("Independent clips").save_as(&saved, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    for i in 0..2 {
        let actor = GuidResolver::resolve(&reopened, guids[i]).unwrap();
        assert_eq!(GuidResolver::guid_of(&world, [source, target][i]), Some(guids[i]));
        assert_eq!(reopened.get_component::<Transform>(actor), Some(&bases[i]));
        assert_eq!(world.get_component::<Transform>([source, target][i]), Some(&bases[i]));
        assert_eq!(reopened.get_component::<TranslationXTrack>(actor),
                   world.get_component::<TranslationXTrack>([source, target][i]));
        assert_eq!(reopened.get_component::<TranslationXTrack>(actor).unwrap().duration(), 1.25);
        assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
        let ui = frame(&mut reopened, &mut undo, actor, vec![]);
        click(&mut reopened, &mut undo, actor, ui.preview.unwrap());
        play_half(&mut reopened, &mut undo, actor);
    }
    pose(&reopened);
    assert_eq!(paint(&reopened), edited_frame);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Clip copy: destination-only Undo/Redo, no overwrite or transport sharing; edited source (0.5,0.6,0.25) and destination (-0.5,-0.6,0.25) at t=.5 survive reopen with original bases/GUIDs and exact Vulkan pixels.");
}

#[test]
fn authored_axis_step_boundary_undo_and_rendered_reopen() {
    use redox_editor_core::{GuidResolver, UndoStack, translation_track::{
        TranslationAxis::{X, Y, Z}, TranslationInterpolation::{Linear, Step},
        TranslationXTrack, TranslationXPreview,
    }};
    use redox_editor_ui::translation_track::{TrackWidgets, show};
    let mut world = redox_ecs::World::new();
    let actor = world.spawn();
    let base = Transform { translation: Vec3::new(0.0, 0.0, 0.25), ..Transform::IDENTITY };
    world.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut world, actor);
    let mut clip = TranslationXTrack::default();
    for (axis, time, value) in [
        (X, 0.25, -0.75), (X, 0.5, 0.75), (X, 0.75, -0.75),
        (Y, 0.25, -0.25), (Y, 0.75, 0.25),
    ] {
        assert!(clip.set_axis_key(axis, None, time, value));
    }
    world.add_component(actor, clip.clone());
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = TrackWidgets::default();
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };

    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.preview.unwrap());
    let view = click(&mut world, &mut undo, actor, view.interpolation_choices[1].unwrap());
    assert_eq!(undo.entries().len(), 1);
    let edited = world.get_component::<TranslationXTrack>(actor).unwrap().clone();
    assert_eq!(edited.interpolation(X), Step);
    assert_eq!(edited.interpolation(Y), Linear);
    assert_eq!(edited.interpolation(Z), Linear);
    for axis in [X, Y, Z] {
        assert_eq!(edited.keys_for(axis), clip.keys_for(axis));
    }
    click(&mut world, &mut undo, actor, view.interpolation_choices[1].unwrap());
    assert_eq!(undo.entries().len(), 1, "choosing current interpolation is a no-op");
    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.axes[1].unwrap());
    click(&mut world, &mut undo, actor, view.interpolation_choices[0].unwrap());
    assert_eq!(undo.entries().len(), 1, "switching axis does not change its policy");
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-step-clip-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };

    let scrub = |world: &mut redox_ecs::World, actor, t| {
        world.get_component_mut::<TranslationXPreview>(actor).unwrap().scrub(t);
    };
    let pose = |world: &redox_ecs::World| {
        crate::render_entities::collect_editor_viewport_draws(world)[0].transform.translation
    };
    scrub(&mut world, actor, 0.49);
    let left = paint(&world);
    assert!(pose(&world).abs_diff_eq(Vec3::new(-0.75, -0.01, 0.25), 0.00001));
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&clip));
    assert!(!undo.is_dirty());
    assert!(pose(&world).abs_diff_eq(Vec3::new(0.69, -0.01, 0.25), 0.00001));
    assert_ne!(paint(&world), left);
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(paint(&world), left);
    let mut frames = vec![left];
    for (t, y) in [(0.5, 0.0), (0.51, 0.01)] {
        scrub(&mut world, actor, t);
        assert!(pose(&world).abs_diff_eq(Vec3::new(0.75, y, 0.25), 0.00001));
        frames.push(paint(&world));
    }
    assert_ne!(frames[0], frames[1]);
    let saved = scratch.join("step.scene.ron");
    redox_editor_scene::SceneDocument::new("Interpolation").save_as(&saved, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<Transform>(actor), Some(&base));
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor), Some(&edited));
    assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
    let view = frame(&mut reopened, &mut undo, actor, vec![]);
    click(&mut reopened, &mut undo, actor, view.preview.unwrap());
    for (t, expected) in [0.49, 0.5, 0.51].into_iter().zip(frames) {
        scrub(&mut reopened, actor, t);
        assert_eq!(paint(&reopened), expected);
    }
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Axis interpolation: t=.49/.50/.51 X=-.75/.75/.75, Y=-.01/0/.01, unkeyed Z=.25; undo returns linear X=.69 at .49; Vulkan frames exact on reopen.");
}

#[test]
fn authored_xyz_reverse_transport_keeps_scene_clean_and_renders() {
    use redox_editor_core::{GuidResolver, UndoStack, translation_track::{
        TranslationAxis::{X, Y}, TranslationInterpolation::Step,
        TranslationXTrack, TranslationXPreview,
    }};
    use redox_editor_ui::translation_track::{TrackWidgets, advance_previews, show};

    let mut world = redox_ecs::World::new();
    let actor = world.spawn();
    let base = Transform { translation: Vec3::new(0.0, 0.0, 0.25), ..Transform::IDENTITY };
    world.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut world, actor);
    let mut clip = TranslationXTrack::default();
    for (axis, time, value) in [
        (X, 0.25, -0.75), (X, 0.5, 0.75), (X, 0.75, -0.75),
        (Y, 0.0, -0.5), (Y, 1.0, 0.5),
    ] {
        assert!(clip.set_axis_key(axis, None, time, value));
    }
    clip.set_interpolation(X, Step);
    world.add_component(actor, clip.clone());
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = TrackWidgets::default();
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };


    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.preview.unwrap());
    let view = click(&mut world, &mut undo, actor, view.reverse.unwrap());
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    let clock = |world: &redox_ecs::World| *world.get_component::<TranslationXPreview>(actor).unwrap();
    assert!(clock(&world).reverse && clock(&world).playing);
    assert_eq!(clock(&world).time, 1.0);
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.75);
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    assert!(!clock(&world).playing);
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.75);
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-reverse-clip-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };


    let pose = |world: &redox_ecs::World| {
        crate::render_entities::collect_editor_viewport_draws(world)[0].transform.translation
    };
    advance_previews(&mut world, 0.125);
    assert_eq!(clock(&world).time, 0.625);
    assert_eq!(pose(&world), Vec3::new(0.75, 0.125, 0.25));
    let before_key = paint(&world);
    advance_previews(&mut world, 0.125);
    assert_eq!(clock(&world).time, 0.50);
    assert_eq!(pose(&world), Vec3::new(0.75, 0.0, 0.25));
    advance_previews(&mut world, 0.125);
    assert_eq!(clock(&world).time, 0.375);
    assert_eq!(pose(&world), Vec3::new(-0.75, -0.125, 0.25));
    assert_ne!(paint(&world), before_key);

    // One ordinary ruler click pauses reverse and evaluates the scrubbed pose.
    let ruler = view.timeline_ruler.unwrap();
    let (left, right) = view.lane_scale.unwrap();
    let point = egui::pos2(left + (right-left)*0.625, ruler.center().y);
    let view = click(&mut world, &mut undo, actor, egui::Rect::from_center_size(point, egui::Vec2::ZERO));
    assert!(!clock(&world).playing);
    assert!(clock(&world).reverse);
    assert!((clock(&world).time - 0.625).abs() < 0.00001);
    advance_previews(&mut world, 0.125);
    assert_eq!(paint(&world), before_key);

    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    // Changing direction mid-play does not jump the playhead.
    let held = clock(&world).time;
    let view = click(&mut world, &mut undo, actor, view.reverse.unwrap());
    assert_eq!(clock(&world).time, held);
    advance_previews(&mut world, 0.125);
    assert!((clock(&world).time - 0.75).abs() < 0.00001);
    let view = click(&mut world, &mut undo, actor, view.reverse.unwrap());
    advance_previews(&mut world, 1.0);
    assert_eq!(clock(&world).time, 0.0);
    assert!(!clock(&world).playing);

    let view = click(&mut world, &mut undo, actor, view.looping.unwrap());
    click(&mut world, &mut undo, actor, view.play.unwrap());
    assert_eq!(clock(&world).time, 1.0);
    advance_previews(&mut world, 1.125);
    assert_eq!(clock(&world).time, 0.875);
    assert!(clock(&world).playing && clock(&world).looping);
    assert_eq!(pose(&world), Vec3::new(-0.75, 0.375, 0.25));
    assert!(!undo.is_dirty() && undo.entries().is_empty());
    assert_eq!(world.get_component::<Transform>(actor), Some(&base));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&clip));
    let saved = scratch.join("reverse.scene.ron");
    redox_editor_scene::SceneDocument::new("Reverse preview").save_as(&saved, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<Transform>(actor), Some(&base));
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor), Some(&clip));
    assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
    let view = frame(&mut reopened, &mut undo, actor, vec![]);
    click(&mut reopened, &mut undo, actor, view.preview.unwrap());
    let reopened_preview = reopened.get_component::<TranslationXPreview>(actor).unwrap();
    assert_eq!(reopened_preview.time, 0.0);
    assert!(!reopened_preview.reverse && !reopened_preview.playing && !reopened_preview.looping);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Reverse editor-only: .625/.500/.375 X=+.75/+.75/-.75, Y=+.125/0/-.125; actual Vulkan frames, scrub pauses and reproduces .625, forward toggle no jump, zero clamp and loop -> .875; reopen resets all transport.");
}

#[test]
fn authored_xyz_preview_speed_scales_ticks_not_timeline_or_scene() {
    use redox_editor_core::{GuidResolver, UndoStack, translation_track::{
        TranslationAxis::{X, Y}, TranslationPreviewSpeed::{Double, Half, Normal},
        TranslationXTrack, TranslationXPreview,
    }};
    use redox_editor_ui::translation_track::{TrackWidgets, advance_previews, show};

    let mut world = redox_ecs::World::new();
    let actor = world.spawn();
    let base = Transform { translation: Vec3::new(0.0, 0.0, 0.25), ..Transform::IDENTITY };
    world.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut world, actor);
    let mut clip = TranslationXTrack::default();
    for (axis, time, value) in [
        (X, 0.0, -0.75), (X, 1.0, 0.75), (Y, 0.0, -0.5), (Y, 1.0, 0.5),
    ] {
        assert!(clip.set_axis_key(axis, None, time, value));
    }
    world.add_component(actor, clip.clone());
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = TrackWidgets::default();
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };



    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.preview.unwrap());
    let clock = |world: &redox_ecs::World| *world.get_component::<TranslationXPreview>(actor).unwrap();
    assert_eq!(clock(&world).speed, Normal);
    let ruler_range = view.timeline_range;
    let view = click(&mut world, &mut undo, actor, view.speed_choices[0].unwrap());
    assert_eq!(view.timeline_range, ruler_range);
    assert_eq!(clock(&world).speed, Half);
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-speed-clip-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };



    let pose = |world: &redox_ecs::World| {
        crate::render_entities::collect_editor_viewport_draws(world)[0].transform.translation
    };
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.125);
    assert_eq!(pose(&world), Vec3::new(-0.5625, -0.375, 0.25));
    let eighth = paint(&world);
    let view = click(&mut world, &mut undo, actor, view.speed_choices[2].unwrap());
    assert_eq!(clock(&world).speed, Double);
    assert_eq!(clock(&world).time, 0.125);
    assert!(clock(&world).playing);
    assert_eq!(view.timeline_range, ruler_range);
    assert_eq!(paint(&world), eighth);
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.625);
    assert_eq!(pose(&world), Vec3::new(0.1875, 0.125, 0.25));
    let faster = paint(&world);
    assert_ne!(faster, eighth);
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    let view = click(&mut world, &mut undo, actor, view.speed_choices[1].unwrap());
    let view = click(&mut world, &mut undo, actor, view.reverse.unwrap());
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.625);
    assert_eq!(paint(&world), faster);
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.375);
    let view = click(&mut world, &mut undo, actor, view.speed_choices[0].unwrap());
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.25);
    let view = click(&mut world, &mut undo, actor, view.speed_choices[2].unwrap());
    let (left, right) = view.lane_scale.unwrap();
    let point = egui::pos2(left + (right-left)*0.125, view.timeline_ruler.unwrap().center().y);
    let view = click(&mut world, &mut undo, actor, egui::Rect::from_center_size(point, egui::vec2(1.0, 1.0)));
    assert!(!clock(&world).playing);
    assert_eq!(clock(&world).speed, Double);
    assert!((clock(&world).time - 0.125).abs() < 0.00001);
    advance_previews(&mut world, 0.25);
    assert_eq!(paint(&world), eighth);
    let view = click(&mut world, &mut undo, actor, view.looping.unwrap());
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    advance_previews(&mut world, 0.125);
    assert!((clock(&world).time - 0.875).abs() < 0.00001);
    assert!(pose(&world).abs_diff_eq(Vec3::new(0.5625, 0.375, 0.25), 0.00001));
    assert_ne!(paint(&world), eighth);
    let view = click(&mut world, &mut undo, actor, view.reverse.unwrap());
    click(&mut world, &mut undo, actor, view.speed_choices[1].unwrap());
    advance_previews(&mut world, 0.25);
    assert!((clock(&world).time - 0.125).abs() < 0.00001);
    assert_eq!(paint(&world), eighth);
    assert!(!undo.is_dirty() && undo.entries().is_empty());
    assert_eq!(world.get_component::<Transform>(actor), Some(&base));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&clip));

    let saved = scratch.join("speed.scene.ron");
    redox_editor_scene::SceneDocument::new("Playback speed").save_as(&saved, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<Transform>(actor), Some(&base));
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor), Some(&clip));
    assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
    let view = frame(&mut reopened, &mut undo, actor, vec![]);
    let view = click(&mut reopened, &mut undo, actor, view.preview.unwrap());
    let restored = reopened.get_component::<TranslationXPreview>(actor).unwrap();
    assert_eq!(restored.speed, Normal);
    assert_eq!(restored.time, 0.0);
    assert!(!restored.playing && !restored.reverse && !restored.looping);
    click(&mut reopened, &mut undo, actor, view.play.unwrap());
    advance_previews(&mut reopened, 0.125);
    assert_eq!(paint(&reopened), eighth);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Authored rate: forward half .125 then double .625, normal reverse .375 then half .25, scrub pauses at .125, double reverse wraps .875; 1x forward wraps back .125, exact Vulkan pixel replay and reset on reopen.");
}

#[test]
fn authored_xyz_key_navigation_unifies_times_and_reveals_while_pausing() {
    use redox_editor_core::{GuidResolver, UndoStack, translation_track::{
        TranslationAxis::{X, Y, Z}, TranslationXTrack, TranslationXPreview,
    }};
    use redox_editor_ui::translation_track::{TrackWidgets, advance_previews, show};

    let mut world = redox_ecs::World::new();
    let actor = world.spawn();
    let base = Transform::IDENTITY;
    world.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut world, actor);
    let mut clip = TranslationXTrack::default();
    for (axis, time, value) in [
        (X, 0.125, -0.75), (X, 0.375, 0.75), (Y, 0.375, -0.5), (Y, 0.875, 0.5),
        (Z, 0.625, 0.25), (Z, 0.875, 0.5),
    ] {
        assert!(clip.set_axis_key(axis, None, time, value));
    }
    world.add_component(actor, clip.clone());
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = TrackWidgets::default();
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };




    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.preview.unwrap());
    let clock = |world: &redox_ecs::World| *world.get_component::<TranslationXPreview>(actor).unwrap();
    assert_eq!(view.key_nav_targets, [None, Some(0.125)]);
    let view = click(&mut world, &mut undo, actor, view.key_nav[0].unwrap());
    assert_eq!(clock(&world).time, 0.0);
    let view = click(&mut world, &mut undo, actor, view.key_nav[1].unwrap());
    assert_eq!(clock(&world).time, 0.125);
    let view = click(&mut world, &mut undo, actor, view.zoom_in.unwrap());
    let view = click(&mut world, &mut undo, actor, view.zoom_in.unwrap());
    let view = click(&mut world, &mut undo, actor, view.grid_choices[2].unwrap());
    assert_eq!(view.timeline_range, Some((0.0, 0.25)));
    assert_eq!(view.key_nav_targets, [None, Some(0.375)]);
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-key-nav-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };




    let pose = |world: &redox_ecs::World| {
        crate::render_entities::collect_editor_viewport_draws(world)[0].transform.translation
    };
    let view = click(&mut world, &mut undo, actor, view.key_nav[1].unwrap());
    assert_eq!(clock(&world).time, 0.375, "hidden, off-grid key is reached exactly");
    assert_eq!(view.timeline_range, Some((0.25, 0.5)), "jump pans without changing zoom");
    assert_eq!(view.key_nav_targets, [Some(0.125), Some(0.625)], "shared X/Y key isn't visited twice");
    assert_eq!(pose(&world), Vec3::new(0.75, -0.5, 0.25));
    let shared = paint(&world);
    click(&mut world, &mut undo, actor, view.play.unwrap());
    advance_previews(&mut world, 0.125);
    let view = frame(&mut world, &mut undo, actor, vec![]);
    assert!(clock(&world).playing);
    assert_eq!(clock(&world).time, 0.5);
    assert_eq!(view.key_nav_targets, [Some(0.375), Some(0.625)]);
    let view = click(&mut world, &mut undo, actor, view.key_nav[0].unwrap());
    assert_eq!(clock(&world).time, 0.375);
    assert!(!clock(&world).playing);
    advance_previews(&mut world, 0.25);
    assert_eq!(paint(&world), shared);
    assert_eq!(view.timeline_range, Some((0.25, 0.5)), "visible jump preserves the window");
    let view = click(&mut world, &mut undo, actor, view.key_nav[1].unwrap());
    assert_eq!(clock(&world).time, 0.625);
    assert_eq!(pose(&world), Vec3::new(0.75, 0.0, 0.25));
    assert_ne!(paint(&world), shared);
    let view = click(&mut world, &mut undo, actor, view.key_nav[1].unwrap());
    assert_eq!(clock(&world).time, 0.875);
    assert_eq!(view.key_nav_targets, [Some(0.625), None]);
    assert_eq!(view.timeline_range, Some((0.75, 1.0)));
    let last = paint(&world);
    let view = click(&mut world, &mut undo, actor, view.key_nav[1].unwrap());
    assert_eq!(clock(&world).time, 0.875, "end is a disabled no-op, not the clip boundary");
    assert_eq!(view.timeline_range, Some((0.75, 1.0)));
    assert_eq!(paint(&world), last);
    assert!(undo.entries().is_empty() && !undo.is_dirty());
    assert_eq!(world.get_component::<Transform>(actor), Some(&base));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&clip));

    let saved = scratch.join("key-nav.scene.ron");
    redox_editor_scene::SceneDocument::new("Key navigation").save_as(&saved, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<Transform>(actor), Some(&base));
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor), Some(&clip));
    assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
    let view = frame(&mut reopened, &mut undo, actor, vec![]);
    let view = click(&mut reopened, &mut undo, actor, view.preview.unwrap());
    let view = click(&mut reopened, &mut undo, actor, view.key_nav[1].unwrap());
    let view = click(&mut reopened, &mut undo, actor, view.key_nav[1].unwrap());
    assert_eq!(view.key_nav_targets, [Some(0.125), Some(0.625)]);
    assert_eq!(paint(&reopened), shared);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("XYZ key navigation .125/.375/.625/.875, shared times once; off-grid hidden keys revealed at 4x, pauses active transport, no end wrap/history; exact Vulkan frame after reopen.");
}

#[test]
fn authored_xyz_preview_range_limits_transport_not_scrub_or_scene() {
    use redox_editor_core::{GuidResolver, UndoStack, translation_track::{
        TranslationAxis::{X, Y}, TranslationXTrack, TranslationXPreview,
    }};
    use redox_editor_ui::translation_track::{TrackWidgets, advance_previews, show};

    let mut world = redox_ecs::World::new();
    let actor = world.spawn();
    let base = Transform { translation: Vec3::new(0.0, 0.0, 0.25), ..Transform::IDENTITY };
    world.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut world, actor);
    let mut clip = TranslationXTrack::default();
    for (axis, time, value) in [
        (X, 0.0, -0.75), (X, 1.0, 0.75), (Y, 0.0, -0.5), (Y, 1.0, 0.5),
    ] {
        assert!(clip.set_axis_key(axis, None, time, value));
    }
    world.add_component(actor, clip.clone());
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = TrackWidgets::default();
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };





    let scrub = |world: &mut redox_ecs::World, undo: &mut UndoStack, view: &TrackWidgets, t| {
        let ruler = view.timeline_ruler.unwrap();
        let (left, right) = view.lane_scale.unwrap();
        let point = egui::pos2(left + (right-left)*t, ruler.center().y);
        click(world, undo, actor, egui::Rect::from_center_size(point, egui::vec2(1.0, 1.0)))
    };
    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.preview.unwrap());
    assert_eq!(view.preview_range, Some((0.0, 1.0)));
    let view = scrub(&mut world, &mut undo, &view, 0.25);
    let view = click(&mut world, &mut undo, actor, view.preview_range_buttons[0].unwrap());
    assert_eq!(view.preview_range, Some((0.25, 1.0)));
    assert!(!view.preview_range_enabled[1], "zero range must be unavailable");
    let view = click(&mut world, &mut undo, actor, view.preview_range_buttons[1].unwrap());
    assert_eq!(view.preview_range, Some((0.25, 1.0)));
    let view = scrub(&mut world, &mut undo, &view, 0.75);
    let view = click(&mut world, &mut undo, actor, view.preview_range_buttons[1].unwrap());
    assert_eq!(view.preview_range, Some((0.25, 0.75)));
    assert!(!view.preview_range_enabled[0]);
    let view = scrub(&mut world, &mut undo, &view, 0.875);
    assert!(!view.preview_range_enabled[0], "inverted range must be unavailable");
    let view = click(&mut world, &mut undo, actor, view.preview_range_buttons[0].unwrap());
    assert_eq!(view.preview_range, Some((0.25, 0.75)));
    let view = scrub(&mut world, &mut undo, &view, 0.125);
    let clock = |world: &redox_ecs::World| *world.get_component::<TranslationXPreview>(actor).unwrap();
    assert_eq!(clock(&world).time, 0.125, "manual scrub works outside the range");
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    assert_eq!(clock(&world).time, 0.25);
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-preview-range-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };





    let pose = |world: &redox_ecs::World| {
        crate::render_entities::collect_editor_viewport_draws(world)[0].transform.translation
    };
    advance_previews(&mut world, 0.375);
    assert_eq!(clock(&world).time, 0.625);
    assert_eq!(pose(&world), Vec3::new(0.1875, 0.125, 0.25));
    let interior = paint(&world);
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.75);
    assert!(!clock(&world).playing);
    assert_eq!(pose(&world), Vec3::new(0.375, 0.25, 0.25));
    assert_ne!(paint(&world), interior);
    let view = click(&mut world, &mut undo, actor, view.reverse.unwrap());
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    advance_previews(&mut world, 0.375);
    assert_eq!(clock(&world).time, 0.375);
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.25);
    assert!(!clock(&world).playing);
    assert_eq!(pose(&world), Vec3::new(-0.375, -0.25, 0.25));

    let view = click(&mut world, &mut undo, actor, view.looping.unwrap());
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    assert_eq!(clock(&world).time, 0.75, "reverse restart uses marked Out");
    advance_previews(&mut world, 0.625);
    assert_eq!(clock(&world).time, 0.625);
    assert_eq!(paint(&world), interior);
    let view = click(&mut world, &mut undo, actor, view.reverse.unwrap());
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.375);
    assert!(clock(&world).playing);
    let view = click(&mut world, &mut undo, actor, view.preview_range_buttons[2].unwrap());
    assert_eq!(view.preview_range, Some((0.0, 1.0)));
    assert_eq!(clock(&world).time, 0.375);
    assert!(!clock(&world).playing);
    // Keep an active range at save time to prove it is absent after reopen.
    let view = scrub(&mut world, &mut undo, &view, 0.375);
    click(&mut world, &mut undo, actor, view.preview_range_buttons[0].unwrap());
    assert_eq!(clock(&world).playback_range(), (0.375, 1.0));
    assert!(undo.entries().is_empty() && !undo.is_dirty());
    assert_eq!(world.get_component::<Transform>(actor), Some(&base));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&clip));

    let saved = scratch.join("preview-range.scene.ron");
    redox_editor_scene::SceneDocument::new("Preview range").save_as(&saved, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let new_actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<Transform>(new_actor), Some(&base));
    assert_eq!(reopened.get_component::<TranslationXTrack>(new_actor), Some(&clip));
    assert!(reopened.get_component::<TranslationXPreview>(new_actor).is_none());
    let view = frame(&mut reopened, &mut undo, new_actor, vec![]);
    let view = click(&mut reopened, &mut undo, new_actor, view.preview.unwrap());
    assert_eq!(view.preview_range, Some((0.0, 1.0)));
    click(&mut reopened, &mut undo, new_actor, view.play.unwrap());
    advance_previews(&mut reopened, 0.625);
    assert_eq!(paint(&reopened), interior);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Authored audition [.25,.75]: invalid Set In/Out inert; stop .75/.25, reverse loop .625, forward loop .375, reset holds time, full range and exact Vulkan pixels after reopen.");
}

#[test]
fn authored_xyz_range_from_visible_selection_is_atomic_and_rendered() {
    use redox_editor_core::{GuidResolver, UndoStack, translation_track::{
        TranslationAxis::{X, Y, Z}, TranslationPreviewSpeed::Half, TranslationXTrack, TranslationXPreview,
    }};
    use redox_editor_ui::translation_track::{TrackWidgets, advance_previews, show};

    let mut world = redox_ecs::World::new();
    let actor = world.spawn();
    let base = Transform::IDENTITY;
    world.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut world, actor);
    let mut clip = TranslationXTrack::default();
    for (axis, time, value) in [
        (X, 0.25, -0.5), (X, 0.75, 0.5), (X, 0.875, 0.75),
        (Y, 0.25, -0.25), (Y, 0.5, 0.0), (Y, 0.75, 0.25),
        (Z, 0.625, 0.25), (Z, 0.75, 0.5),
    ] {
        assert!(clip.set_axis_key(axis, None, time, value));
    }
    world.add_component(actor, clip.clone());
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = TrackWidgets::default();
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };






    let shift_click = |world: &mut redox_ecs::World, undo: &mut UndoStack, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::SHIFT,
        };
        frame(world, undo, actor, vec![egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)])
    };
    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.preview.unwrap());
    let ruler = view.timeline_ruler.unwrap();
    let (left, right) = view.lane_scale.unwrap();
    let cursor = egui::pos2(left + (right-left)*0.375, ruler.center().y);
    let view = click(&mut world, &mut undo, actor, egui::Rect::from_center_size(cursor, egui::vec2(1.0, 1.0)));
    let view = click(&mut world, &mut undo, actor, view.speed_choices[0].unwrap());
    let view = click(&mut world, &mut undo, actor, view.reverse.unwrap());
    let view = click(&mut world, &mut undo, actor, view.looping.unwrap());
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    let clock = |world: &redox_ecs::World| *world.get_component::<TranslationXPreview>(actor).unwrap();
    let snapshot = |world: &redox_ecs::World| {
        let state = clock(world);
        (state.time, state.playback_range(), state.playing, state.looping, state.reverse, state.speed)
    };
    let running = (0.375, (0.0, 1.0), true, true, true, Half);
    assert_eq!(snapshot(&world), running);
    let no_range = |world: &mut redox_ecs::World, undo: &mut UndoStack, view: TrackWidgets| {
        assert_eq!(view.range_selection_span, None);
        let view = click(world, undo, actor, view.range_from_selection.unwrap());
        assert_eq!(snapshot(world), running);
        view
    };
    let view = no_range(&mut world, &mut undo, view);
    let view = click(&mut world, &mut undo, actor, view.lane_markers[0][0]);
    assert_eq!(view.selected_key_count, 1);
    let view = no_range(&mut world, &mut undo, view);
    let view = shift_click(&mut world, &mut undo, view.lane_markers[1][0]);
    assert_eq!(view.selected_key_count, 2);
    let view = no_range(&mut world, &mut undo, view);
    let view = shift_click(&mut world, &mut undo, view.lane_markers[2][1]);
    assert_eq!(view.range_selection_span, Some((0.25, 0.75)));
    let view = click(&mut world, &mut undo, actor, view.zoom_in.unwrap());
    assert_eq!(view.timeline_range, Some((0.125, 0.625)));
    assert_eq!(view.selected_key_count, 2);
    let view = no_range(&mut world, &mut undo, view);
    let view = click(&mut world, &mut undo, actor, view.zoom_out.unwrap());
    let view = shift_click(&mut world, &mut undo, view.lane_markers[2][1]);
    assert_eq!(view.range_selection_span, Some((0.25, 0.75)));
    // Simulate an existing selected key invalidated before the command.
    world.get_component_mut::<TranslationXTrack>(actor).unwrap().remove_axis_key(Z, 1);
    let view = frame(&mut world, &mut undo, actor, vec![]);
    let _ = no_range(&mut world, &mut undo, view);
    assert!(world.get_component_mut::<TranslationXTrack>(actor).unwrap().set_axis_key(Z, None, 0.75, 0.5));
    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = shift_click(&mut world, &mut undo, view.lane_markers[2][1]);
    assert_eq!(view.selected_atoms, vec![(X,0.25), (Y,0.25), (Z,0.75)]);
    let view = click(&mut world, &mut undo, actor, view.range_from_selection.unwrap());
    assert_eq!(view.preview_range, Some((0.25,0.75)));
    assert_eq!(snapshot(&world), (0.375, (0.25, 0.75), false, true, true, Half));
    assert_eq!(view.selected_key_count, 3);
    let view = click(&mut world, &mut undo, actor, view.speed_choices[1].unwrap());
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-range-selection-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };






    let pose = |world: &redox_ecs::World| {
        crate::render_entities::collect_editor_viewport_draws(world)[0].transform.translation
    };
    assert_eq!(pose(&world), Vec3::new(-0.25, -0.125, 0.25));
    let at_three_eighths = paint(&world);
    let view = click(&mut world, &mut undo, actor, view.play.unwrap());
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.625);
    assert_eq!(pose(&world), Vec3::new(0.25, 0.125, 0.25));
    assert_ne!(paint(&world), at_three_eighths);
    click(&mut world, &mut undo, actor, view.reverse.unwrap());
    advance_previews(&mut world, 0.25);
    assert_eq!(clock(&world).time, 0.375);
    assert_eq!(paint(&world), at_three_eighths);
    assert!(undo.entries().is_empty() && !undo.is_dirty());
    assert_eq!(world.get_component::<Transform>(actor), Some(&base));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&clip));

    let saved = scratch.join("selection-range.scene.ron");
    redox_editor_scene::SceneDocument::new("Selection range").save_as(&saved, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<Transform>(actor), Some(&base));
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor), Some(&clip));
    assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
    let mut fresh_undo = UndoStack::default();
    let view = frame(&mut reopened, &mut fresh_undo, actor, vec![]);
    let view = click(&mut reopened, &mut fresh_undo, actor, view.preview.unwrap());
    assert_eq!(view.preview_range, Some((0.0, 1.0)));
    click(&mut reopened, &mut fresh_undo, actor, view.play.unwrap());
    advance_previews(&mut reopened, 0.375);
    assert_eq!(paint(&reopened), at_three_eighths);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("XYZ selection range [.25,.75]: empty/single/shared-only/zoom-hidden/stale cannot mutate live transport; valid range preserves cursor/selection and pauses atomically; reverse/forward wraps .625/.375; clean reopen with identical Vulkan .375.");
}

#[test]
fn authored_scale_x_is_independent_and_reopens_through_inspector() {
    use redox_editor_core::{GuidResolver, UndoStack, scale_track::{ScaleXPreview, ScaleXTrack},
        translation_track::{TranslationAxis::{X, Y, Z}, TranslationXPreview, TranslationXTrack}};
    use redox_editor_ui::scale_track::{ScaleTrackWidgets, show};
    let mut world = redox_ecs::World::new();
    let actor = world.spawn();
    let base = Transform { translation: Vec3::new(-0.25, 0.125, 0.0),
        scale: Vec3::new(0.875, 0.75, 0.5), ..Transform::IDENTITY };
    world.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut world, actor);
    let mut translation = TranslationXTrack::default();
    for (axis, time, value) in [(X, 0.0, 0.25), (X, 1.0, 0.75), (Y, 0.25, 0.125), (Z, 0.25, 0.0)] {
        assert!(translation.set_axis_key(axis, None, time, value));
    }
    world.add_component(actor, translation.clone());
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = ScaleTrackWidgets::default();
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };







    let number = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect, text: &str| {
        click(world, undo, actor, rect);
        let key = |key, modifiers| egui::Event::Key {
            key, physical_key: None, pressed: true, repeat: false, modifiers,
        };
        frame(world, undo, actor, vec![key(egui::Key::A, egui::Modifiers::COMMAND), egui::Event::Text(text.into())]);
        frame(world, undo, actor, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        frame(world, undo, actor, vec![])
    };
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-scale-track-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };







    let legacy = scratch.join("legacy.scene.ron");
    redox_editor_scene::SceneDocument::new("Legacy translation fields").save_as(&legacy, &registry, &mut world).unwrap();
    assert!(!std::fs::read_to_string(&legacy).unwrap().contains("ScaleXTrack"));
    let mut old = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&legacy, &registry, &mut old, &scratch).unwrap();
    let old_actor = GuidResolver::resolve(&old, guid).unwrap();
    assert!(old.get_component::<ScaleXTrack>(old_actor).is_none());
    assert_eq!(old.get_component::<TranslationXTrack>(old_actor), Some(&translation));
    assert_eq!(crate::render_entities::collect_editor_viewport_draws(&old)[0].transform, base);
    assert_eq!(paint(&old), paint(&world));
    let mut translation_preview = TranslationXPreview::new(1.0);
    translation_preview.scrub(0.25);
    world.add_component(actor, translation_preview);
    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.create.unwrap());
    assert_eq!(undo.entries().len(), 1);
    let view = click(&mut world, &mut undo, actor, view.preview.unwrap());
    assert_eq!(crate::render_entities::collect_editor_viewport_draws(&world)[0].transform.scale, base.scale);
    let view = number(&mut world, &mut undo, actor, view.value.unwrap(), "0.5");
    let view = click(&mut world, &mut undo, actor, view.apply.unwrap());
    let view = click(&mut world, &mut undo, actor, view.add.unwrap());
    let view = number(&mut world, &mut undo, actor, view.key_time.unwrap(), "0.75");
    let view = number(&mut world, &mut undo, actor, view.value.unwrap(), "1.5");
    let view = click(&mut world, &mut undo, actor, view.apply.unwrap());
    assert_eq!(world.get_component::<ScaleXTrack>(actor).unwrap().keys(), &[(0.0,0.5), (0.75,1.5)]);
    assert_eq!(undo.entries().len(), 3);
    undo.mark_saved();
    let view = number(&mut world, &mut undo, actor, view.scrub.unwrap(), "0.375");
    assert_eq!(world.get_component::<ScaleXPreview>(actor).unwrap().time, 0.375);
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.25);
    let read = |world: &redox_ecs::World| crate::render_entities::collect_editor_viewport_draws(world)[0].transform;
    let original = read(&world);
    assert_eq!(original.translation, Vec3::new(0.375, 0.125, 0.0));
    assert_eq!(original.scale, Vec3::new(1.0, 0.75, 0.5));
    let initial_frame = paint(&world);
    let view = number(&mut world, &mut undo, actor, view.value.unwrap(), "-1");
    let view = click(&mut world, &mut undo, actor, view.apply.unwrap());
    assert_eq!(read(&world), original);
    assert_eq!(undo.entries().len(), 3);
    assert!(!undo.is_dirty());
    let view = number(&mut world, &mut undo, actor, view.value.unwrap(), "2");
    click(&mut world, &mut undo, actor, view.apply.unwrap());
    assert_eq!(undo.entries().len(), 4);
    assert_eq!(read(&world).scale, Vec3::new(1.25, 0.75, 0.5));
    assert_eq!(read(&world).translation, original.translation);
    let edited_frame = paint(&world);
    assert_ne!(edited_frame, initial_frame);
    assert!(undo.undo(&mut world, &registry));
    assert_eq!(paint(&world), initial_frame);
    assert!(!undo.is_dirty());
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(paint(&world), edited_frame);
    assert_eq!(world.get_component::<Transform>(actor), Some(&base));
    assert_eq!(crate::render_entities::collect_viewport_draws(&world)[0].transform, base);
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&translation));
    let saved = scratch.join("scale.scene.ron");
    redox_editor_scene::SceneDocument::new("Scale X property").save_as(&saved, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<Transform>(actor), Some(&base));
    assert_eq!(reopened.get_component::<ScaleXTrack>(actor).unwrap().keys(), &[(0.0,0.5), (0.75,2.0)]);
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor), Some(&translation));
    assert!(reopened.get_component::<ScaleXPreview>(actor).is_none());
    assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
    assert_eq!(read(&reopened), base);
    reopened.add_component(actor, translation_preview);
    let context_before = undo.entries().len();
    let view = frame(&mut reopened, &mut undo, actor, vec![]);
    let view = click(&mut reopened, &mut undo, actor, view.preview.unwrap());
    number(&mut reopened, &mut undo, actor, view.scrub.unwrap(), "0.375");
    assert_eq!(undo.entries().len(), context_before);
    assert_eq!(paint(&reopened), edited_frame);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Separate Scale X: legacy scale .875/.75/.5 and unchanged Translation XYZ, .375 scale scrub 1.0->1.25 at Translation t=.25; one undo/redo exact GPU; invalid mirror rejected and reopen exact pixels.");
}

#[test]
fn authored_scale_follows_translation_time_opt_in_without_losing_manual_scrub() {
    use redox_editor_core::{GuidResolver, UndoStack, scale_track::{ScaleXPreview, ScaleXTrack},
        translation_track::{TranslationXPreview, TranslationXTrack}};
    use redox_editor_ui::{scale_track::{ScaleTrackWidgets, show}, translation_track::advance_previews};
    let mut world = redox_ecs::World::new();
    let actor = world.spawn();
    let base = Transform { translation: Vec3::new(-0.25, 0.125, 0.0),
        scale: Vec3::new(1.0, 0.75, 0.5), ..Transform::IDENTITY };
    world.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut world, actor);
    let mut translation = TranslationXTrack::default();
    assert!(translation.set_duration(1.5));
    assert!(translation.set_key(None, 0.0, 0.25));
    assert!(translation.set_key(None, 1.0, 0.75));
    world.add_component(actor, translation.clone());
    let mut scale = ScaleXTrack::default();
    assert!(scale.set_duration(0.5));
    assert!(scale.set_key(None, 0.0, 0.5));
    assert!(scale.set_key(None, 0.5, 2.0));
    world.add_component(actor, scale.clone());
    let mut source = TranslationXPreview::new(1.5);
    source.scrub(0.375);
    world.add_component(actor, source);
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = ScaleTrackWidgets::default();
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };







    let number = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect, text: &str| {
        click(world, undo, actor, rect);
        let key = |key, modifiers| egui::Event::Key {
            key, physical_key: None, pressed: true, repeat: false, modifiers,
        };
        frame(world, undo, actor, vec![key(egui::Key::A, egui::Modifiers::COMMAND), egui::Event::Text(text.into())]);
        frame(world, undo, actor, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        frame(world, undo, actor, vec![])
    };

    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.preview.unwrap());
    let view = number(&mut world, &mut undo, actor, view.scrub.unwrap(), "0.125");
    assert_eq!(view.sampled_time, Some(0.125));
    assert!(!world.get_component::<ScaleXPreview>(actor).unwrap().follow_translation);
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-scale-follow-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };








    let read = |world: &redox_ecs::World| crate::render_entities::collect_editor_viewport_draws(world)[0].transform;
    assert_eq!(read(&world).scale, Vec3::new(0.875, 0.75, 0.5));
    assert_eq!(read(&world).translation, Vec3::new(0.4375, 0.125, 0.0));
    let independent_frame = paint(&world);
    let view = click(&mut world, &mut undo, actor, view.follow_translation.unwrap());
    assert_eq!(view.sampled_time, Some(0.375), "absolute seconds, not normalized");
    assert!(view.scrub.is_none());
    assert_eq!(read(&world).scale, Vec3::new(1.625, 0.75, 0.5));
    assert_eq!(read(&world).translation, Vec3::new(0.4375, 0.125, 0.0));
    let combined_frame = paint(&world);
    assert_ne!(combined_frame, independent_frame);

    world.get_component_mut::<TranslationXPreview>(actor).unwrap().toggle();
    advance_previews(&mut world, 0.5);
    let view = frame(&mut world, &mut undo, actor, vec![]);
    assert_eq!(view.sampled_time, Some(0.5), "Scale stops sampling after its shorter length");
    assert_eq!(read(&world).scale, Vec3::new(2.0, 0.75, 0.5));
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.875);
    assert_eq!(read(&world).translation, Vec3::new(0.6875, 0.125, 0.0));
    assert_ne!(paint(&world), combined_frame);
    let view = click(&mut world, &mut undo, actor, view.follow_translation.unwrap());
    assert_eq!(view.sampled_time, Some(0.125));
    assert!(view.scrub.is_some());
    assert_eq!(read(&world).scale.x, 0.875);
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.875);

    let view = click(&mut world, &mut undo, actor, view.follow_translation.unwrap());
    assert_eq!(view.sampled_time, Some(0.5));
    world.remove_component::<TranslationXPreview>(actor);
    let view = frame(&mut world, &mut undo, actor, vec![]);
    assert_eq!(view.sampled_time, Some(0.125), "inactive source falls back to saved manual");
    assert_eq!(read(&world).translation, base.translation);
    assert_eq!(read(&world).scale.x, 0.875);
    assert!(world.get_component::<ScaleXPreview>(actor).unwrap().follow_translation);
    world.add_component(actor, source);
    let view = frame(&mut world, &mut undo, actor, vec![]);
    assert_eq!(view.sampled_time, Some(0.375));
    assert_eq!(world.get_component::<ScaleXPreview>(actor).unwrap().time, 0.125);
    assert_eq!(paint(&world), combined_frame);
    assert_eq!(world.get_component::<ScaleXTrack>(actor), Some(&scale));
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&translation));
    assert_eq!(world.get_component::<Transform>(actor), Some(&base));
    assert!(!undo.is_dirty() && undo.entries().is_empty());

    let saved = scratch.join("scale-follow.scene.ron");
    redox_editor_scene::SceneDocument::new("Linked preview only").save_as(&saved, &registry, &mut world).unwrap();
    let serialized = std::fs::read_to_string(&saved).unwrap();
    assert!(!serialized.contains("follow_translation") && !serialized.contains("ScaleXPreview"));
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<Transform>(actor), Some(&base));
    assert_eq!(reopened.get_component::<ScaleXTrack>(actor), Some(&scale));
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor), Some(&translation));
    assert!(reopened.get_component::<ScaleXPreview>(actor).is_none());
    assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
    assert_eq!(read(&reopened), base);
    reopened.add_component(actor, source);
    let view = frame(&mut reopened, &mut undo, actor, vec![]);
    let view = click(&mut reopened, &mut undo, actor, view.preview.unwrap());
    assert_eq!(view.sampled_time, Some(0.0));
    assert!(view.scrub.is_some());
    let view = click(&mut reopened, &mut undo, actor, view.follow_translation.unwrap());
    assert_eq!(view.sampled_time, Some(0.375));
    assert_eq!(paint(&reopened), combined_frame);
    assert!(!undo.is_dirty() && undo.entries().is_empty());
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Opt-in Scale follow: manual .125 -> Scale .875, absolute Translation .375 -> 1.625, .875 clamps to Scale .5 -> 2, disable/missing source recovers .125, clean reopen exact Vulkan frame.");
}

#[test]
fn authored_local_y_offset_post_multiplies_noncommuting_base_and_reopens() {
    use redox_math::Quat;
    use redox_editor_core::{GuidResolver, UndoStack, local_yaw_track::{LocalYawPreview, LocalYawTrack},
        scale_track::{ScaleXPreview, ScaleXTrack}, translation_track::{TranslationXPreview, TranslationXTrack}};
    use redox_editor_ui::local_yaw_track::{YawTrackWidgets, show};

    let mut world = redox_ecs::World::new();
    let actor = world.spawn();
    let base = Transform { translation: Vec3::new(-0.25, 0.125, 0.0),
        rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_6),
        scale: Vec3::new(0.875, 0.75, 0.5) };
    world.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut world, actor);
    let mut translation = TranslationXTrack::default();
    assert!(translation.set_key(None, 0.0, 0.25));
    assert!(translation.set_key(None, 1.0, 0.75));
    world.add_component(actor, translation.clone());
    let mut scale = ScaleXTrack::default();
    assert!(scale.set_duration(0.5));
    assert!(scale.set_key(None, 0.0, 0.5));
    assert!(scale.set_key(None, 0.5, 2.0));
    world.add_component(actor, scale.clone());
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = YawTrackWidgets::default();
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets = show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };







    let number = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect, text: &str| {
        click(world, undo, actor, rect);
        let key = |key, modifiers| egui::Event::Key {
            key, physical_key: None, pressed: true, repeat: false, modifiers,
        };
        frame(world, undo, actor, vec![key(egui::Key::A, egui::Modifiers::COMMAND), egui::Event::Text(text.into())]);
        frame(world, undo, actor, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        frame(world, undo, actor, vec![])
    };
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-local-yaw-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };








    let saved_legacy = scratch.join("legacy.scene.ron");
    redox_editor_scene::SceneDocument::new("Legacy transform properties").save_as(&saved_legacy, &registry, &mut world).unwrap();
    assert!(!std::fs::read_to_string(&saved_legacy).unwrap().contains("LocalYawTrack"));
    let mut legacy = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved_legacy, &registry, &mut legacy, &scratch).unwrap();
    let old = GuidResolver::resolve(&legacy, guid).unwrap();
    let read = |world: &redox_ecs::World| crate::render_entities::collect_editor_viewport_draws(world)[0].transform;
    assert_eq!(read(&legacy), base);
    assert_eq!(legacy.get_component::<ScaleXTrack>(old), Some(&scale));
    assert_eq!(legacy.get_component::<TranslationXTrack>(old), Some(&translation));
    assert_eq!(paint(&legacy), paint(&world));

    let mut translation_cursor = TranslationXPreview::new(1.0);
    translation_cursor.scrub(0.25);
    let scale_cursor = ScaleXPreview { time: 0.25, ..Default::default() };
    world.add_component(actor, translation_cursor);
    world.add_component(actor, scale_cursor);
    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.create.unwrap());
    let view = click(&mut world, &mut undo, actor, view.preview.unwrap());
    assert_eq!(read(&world).rotation, base.rotation);
    let view = click(&mut world, &mut undo, actor, view.apply.unwrap()); // first key is 0°
    let view = click(&mut world, &mut undo, actor, view.add.unwrap());
    let view = number(&mut world, &mut undo, actor, view.key_time.unwrap(), "0.75");
    let view = number(&mut world, &mut undo, actor, view.degrees.unwrap(), "90");
    let view = click(&mut world, &mut undo, actor, view.apply.unwrap());
    assert_eq!(world.get_component::<LocalYawTrack>(actor).unwrap().keys(), &[(0.0,0.0), (0.75,90.0)]);
    assert_eq!(undo.entries().len(), 3);
    undo.mark_saved();
    let view = number(&mut world, &mut undo, actor, view.scrub.unwrap(), "0.375");
    assert_eq!(world.get_component::<LocalYawPreview>(actor).unwrap().time, 0.375);
    let original = read(&world);
    let positive = std::f32::consts::FRAC_PI_4.sin();
    assert!((original.rotation * Vec3::Z).abs_diff_eq(Vec3::new(positive, -0.5*positive, 0.75_f32.sqrt()*positive), 0.00001));
    assert_eq!(original.translation, Vec3::new(0.375, 0.125, 0.0));
    assert_eq!(original.scale, Vec3::new(1.25, 0.75, 0.5));
    let frame45 = paint(&world);

    let view = number(&mut world, &mut undo, actor, view.key_time.unwrap(), "0");
    let view = click(&mut world, &mut undo, actor, view.apply.unwrap());
    assert_eq!(undo.entries().len(), 3, "refuse collision without history");
    assert_eq!(paint(&world), frame45);
    let view = number(&mut world, &mut undo, actor, view.key_time.unwrap(), "0.75");
    let view = number(&mut world, &mut undo, actor, view.degrees.unwrap(), "180");
    click(&mut world, &mut undo, actor, view.apply.unwrap());
    let edited = read(&world);
    let parent_space = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * base.rotation;
    assert!((edited.rotation * Vec3::Z).abs_diff_eq(Vec3::X, 0.00001));
    assert!(!(edited.rotation * Vec3::Z).abs_diff_eq(parent_space * Vec3::Z, 0.01));
    assert_eq!(edited.translation, original.translation);
    assert_eq!(edited.scale, original.scale);
    assert_eq!(undo.entries().len(), 4);
    let frame90 = paint(&world);
    assert_ne!(frame45, frame90);
    assert!(undo.undo(&mut world, &registry));
    assert!(!undo.is_dirty());
    assert_eq!(paint(&world), frame45);
    assert!(undo.redo(&mut world, &registry));
    assert_eq!(paint(&world), frame90);
    assert_eq!(world.get_component::<Transform>(actor), Some(&base));
    assert_eq!(crate::render_entities::collect_viewport_draws(&world)[0].transform, base);
    assert_eq!(world.get_component::<TranslationXTrack>(actor), Some(&translation));
    assert_eq!(world.get_component::<ScaleXTrack>(actor), Some(&scale));
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.25);
    assert_eq!(world.get_component::<ScaleXPreview>(actor).unwrap().time, 0.25);

    let saved = scratch.join("local-yaw.scene.ron");
    redox_editor_scene::SceneDocument::new("Local Y rotation").save_as(&saved, &registry, &mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<Transform>(actor), Some(&base));
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor), Some(&translation));
    assert_eq!(reopened.get_component::<ScaleXTrack>(actor), Some(&scale));
    assert_eq!(reopened.get_component::<LocalYawTrack>(actor).unwrap().keys(), &[(0.0,0.0), (0.75,180.0)]);
    assert!(reopened.get_component::<LocalYawPreview>(actor).is_none());
    assert_eq!(read(&reopened), base);
    reopened.add_component(actor, translation_cursor);
    reopened.add_component(actor, scale_cursor);
    let view = frame(&mut reopened, &mut undo, actor, vec![]);
    let view = click(&mut reopened, &mut undo, actor, view.preview.unwrap());
    number(&mut reopened, &mut undo, actor, view.scrub.unwrap(), "0.375");
    assert_eq!(paint(&reopened), frame90);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Authored local Y offset: Rx30*Ry45 forward (.707107,-.353553,.612372), then Rx30*Ry90 forward (1,0,0), parent-space order rejected, Translation/ScaleX independent, collision safe and one Undo/Redo; exact reopened Vulkan.");
}

#[test]
fn authored_local_y_and_scale_follow_same_clock_with_independent_fallbacks() {
    use redox_math::Quat;
    use redox_editor_core::{GuidResolver, UndoStack, local_yaw_track::{LocalYawPreview, LocalYawTrack},
        scale_track::{ScaleXPreview, ScaleXTrack}, translation_track::{TranslationXPreview, TranslationXTrack}};
    use redox_editor_ui::{local_yaw_track::YawTrackWidgets, scale_track::ScaleTrackWidgets,
        translation_track::advance_previews};

    let mut world = redox_ecs::World::new();
    let actor = world.spawn();
    let base = Transform { translation: Vec3::new(-0.25, 0.125, 0.0),
        rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_6),
        scale: Vec3::new(0.875, 0.75, 0.5) };
    world.add_component(actor, base);
    let guid = GuidResolver::ensure(&mut world, actor);
    let mut translation = TranslationXTrack::default();
    assert!(translation.set_duration(1.5));
    assert!(translation.set_key(None, 0.0, 0.25));
    assert!(translation.set_key(None, 1.0, 0.75));
    world.add_component(actor, translation.clone());
    let mut scale = ScaleXTrack::default();
    assert!(scale.set_duration(0.5));
    assert!(scale.set_key(None, 0.0, 0.5));
    assert!(scale.set_key(None, 0.5, 2.0));
    world.add_component(actor, scale.clone());
    let mut yaw = LocalYawTrack::default();
    assert!(yaw.set_duration(0.75));
    assert!(yaw.set_key(None, 0.0, 0.0));
    assert!(yaw.set_key(None, 0.75, 180.0));
    world.add_component(actor, yaw.clone());
    let mut source = TranslationXPreview::new(1.5);
    source.scrub(0.375);
    world.add_component(actor, source);
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut undo = UndoStack::default();
    let ctx = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = (ScaleTrackWidgets::default(), YawTrackWidgets::default());
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets.0 = redox_editor_ui::scale_track::show(ui, world, actor, undo);
            widgets.1 = redox_editor_ui::local_yaw_track::show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };







    let number = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect, text: &str| {
        click(world, undo, actor, rect);
        let key = |key, modifiers| egui::Event::Key {
            key, physical_key: None, pressed: true, repeat: false, modifiers,
        };
        frame(world, undo, actor, vec![key(egui::Key::A, egui::Modifiers::COMMAND), egui::Event::Text(text.into())]);
        frame(world, undo, actor, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        frame(world, undo, actor, vec![])
    };

    let view = frame(&mut world, &mut undo, actor, vec![]);
    let view = click(&mut world, &mut undo, actor, view.0.preview.unwrap());
    let view = click(&mut world, &mut undo, actor, view.1.preview.unwrap());
    let view = number(&mut world, &mut undo, actor, view.0.scrub.unwrap(), "0.125");
    let view = number(&mut world, &mut undo, actor, view.1.scrub.unwrap(), "0.25");
    let times = |view: &(ScaleTrackWidgets, YawTrackWidgets)| (view.0.sampled_time, view.1.sampled_time);
    assert_eq!(times(&view), (Some(0.125), Some(0.25)));
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.0), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let scratch = std::env::temp_dir().join(format!("redox-yaw-follow-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");
    let mut paint = |world: &redox_ecs::World| {
        let draws = crate::render_entities::collect_editor_viewport_draws(world);
        host.render(&camera, &draws, None, ViewportShading::Unlit, None, None, Some(world));
        host.screenshot_to_png(&png).unwrap();
        image::open(&png).unwrap().to_rgba8()
    };









    let rendered = |world: &redox_ecs::World| crate::render_entities::collect_editor_viewport_draws(world)[0].transform;
    let direction = |world: &redox_ecs::World| rendered(world).rotation * Vec3::Z;
    let manual_dir = (base.rotation * Quat::from_rotation_y(std::f32::consts::FRAC_PI_3)) * Vec3::Z;
    assert!(direction(&world).abs_diff_eq(manual_dir, 0.00001));
    assert_eq!(rendered(&world).scale, Vec3::new(0.875, 0.75, 0.5));
    let independent_frame = paint(&world);
    let view = click(&mut world, &mut undo, actor, view.0.follow_translation.unwrap());
    assert_eq!(times(&view), (Some(0.375), Some(0.25)));
    assert!(direction(&world).abs_diff_eq(manual_dir, 0.00001));
    let view = click(&mut world, &mut undo, actor, view.1.follow_translation.unwrap());
    assert_eq!(times(&view), (Some(0.375), Some(0.375)));
    assert!(view.0.scrub.is_none() && view.1.scrub.is_none());
    assert_eq!(rendered(&world).translation, Vec3::new(0.4375, 0.125, 0.0));
    assert_eq!(rendered(&world).scale, Vec3::new(1.625, 0.75, 0.5));
    assert!(direction(&world).abs_diff_eq(Vec3::X, 0.00001));
    let linked_frame = paint(&world);
    assert_ne!(linked_frame, independent_frame);

    world.get_component_mut::<TranslationXPreview>(actor).unwrap().toggle();
    advance_previews(&mut world, 0.5);
    let view = frame(&mut world, &mut undo, actor, vec![]);
    assert_eq!(times(&view), (Some(0.5), Some(0.75)));
    assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.875);
    assert_eq!(rendered(&world).translation, Vec3::new(0.6875, 0.125, 0.0));
    assert_eq!(rendered(&world).scale, Vec3::new(2.0, 0.75, 0.5));
    assert!(direction(&world).abs_diff_eq(Vec3::new(0.0, 0.5, -0.75_f32.sqrt()), 0.00001));

    let view = click(&mut world, &mut undo, actor, view.1.follow_translation.unwrap());
    assert_eq!(times(&view), (Some(0.5), Some(0.25)));
    let view = click(&mut world, &mut undo, actor, view.0.follow_translation.unwrap());
    assert_eq!(times(&view), (Some(0.125), Some(0.25)));
    assert!(view.0.scrub.is_some() && view.1.scrub.is_some());
    let view = click(&mut world, &mut undo, actor, view.0.follow_translation.unwrap());
    click(&mut world, &mut undo, actor, view.1.follow_translation.unwrap());

    // The source requires both components: absence of its cursor and temporary
    // exclusion of its authored track both fall back without clearing either link.
    world.remove_component::<TranslationXPreview>(actor);
    let view = frame(&mut world, &mut undo, actor, vec![]);
    assert_eq!(times(&view), (Some(0.125), Some(0.25)));
    assert_eq!(rendered(&world).translation, base.translation);
    assert!(direction(&world).abs_diff_eq(manual_dir, 0.00001));
    world.add_component(actor, source);
    world.remove_component::<TranslationXTrack>(actor);
    let view = frame(&mut world, &mut undo, actor, vec![]);
    assert_eq!(times(&view), (Some(0.125), Some(0.25)));
    assert_eq!(rendered(&world).scale.x, 0.875);
    assert!(world.get_component::<LocalYawPreview>(actor).unwrap().follow_translation);
    assert!(world.get_component::<ScaleXPreview>(actor).unwrap().follow_translation);
    world.add_component(actor, translation.clone());
    let view = frame(&mut world, &mut undo, actor, vec![]);
    assert_eq!(times(&view), (Some(0.375), Some(0.375)));
    assert_eq!(world.get_component::<LocalYawPreview>(actor).unwrap().time, 0.25);
    assert_eq!(world.get_component::<ScaleXPreview>(actor).unwrap().time, 0.125);
    assert_eq!(paint(&world), linked_frame);
    assert_eq!(world.get_component::<Transform>(actor), Some(&base));
    assert!(!undo.is_dirty() && undo.entries().is_empty());

    let saved = scratch.join("yaw-follow.scene.ron");
    redox_editor_scene::SceneDocument::new("Linked preview only").save_as(&saved, &registry, &mut world).unwrap();
    let serialized = std::fs::read_to_string(&saved).unwrap();
    assert!(!serialized.contains("follow_translation") && !serialized.contains("LocalYawPreview"));
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    assert_eq!(reopened.get_component::<Transform>(actor), Some(&base));
    assert_eq!(reopened.get_component::<ScaleXTrack>(actor), Some(&scale));
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor), Some(&translation));
    assert_eq!(reopened.get_component::<LocalYawTrack>(actor), Some(&yaw));
    assert!(reopened.get_component::<LocalYawPreview>(actor).is_none());
    assert!(reopened.get_component::<ScaleXPreview>(actor).is_none());
    assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
    assert_eq!(rendered(&reopened), base);
    reopened.add_component(actor, source);
    let view = frame(&mut reopened, &mut undo, actor, vec![]);
    let view = click(&mut reopened, &mut undo, actor, view.0.preview.unwrap());
    let view = click(&mut reopened, &mut undo, actor, view.1.preview.unwrap());
    assert_eq!(times(&view), (Some(0.0), Some(0.0)));
    let view = click(&mut reopened, &mut undo, actor, view.0.follow_translation.unwrap());
    let view = click(&mut reopened, &mut undo, actor, view.1.follow_translation.unwrap());
    assert_eq!(times(&view), (Some(0.375), Some(0.375)));
    assert_eq!(paint(&reopened), linked_frame);
    assert!(!undo.is_dirty() && undo.entries().is_empty());
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Same actor 1.5/.5/.75: source .375 -> Scale/Yaw .375/.375; live source .875 clamps to .5/.75; both unlinks and missing source restore manual .125/.25, independent reopen and byte-exact linked Vulkan.");
}

#[test]
fn registered_static_gltf_combines_authored_pose_with_nodes_and_reopens() {
    use redox_math::Quat;
    use redox_editor_core::{GuidResolver, UndoStack, local_yaw_track::{LocalYawPreview, LocalYawTrack},
        scale_track::{ScaleXPreview, ScaleXTrack},
        translation_track::{TranslationAxis::X, TranslationXPreview, TranslationXTrack}};
    use redox_editor_scene::SceneDocument;
    use redox_scene::AssetRefs;

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let scratch = std::env::temp_dir().join(format!("redox-gltf-composed-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");

    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.5), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../redox_asset/tests/data/gltf_node_instances.gltf");
    let model = scratch.join("composed.gltf");
    let asset_bytes = std::fs::read(fixture).unwrap();
    std::fs::write(&model, &asset_bytes).unwrap();
    let (assets, _) = redox_asset::AssetRegistry::scan(&scratch).unwrap();
    let asset_guid = assets.guid_of("composed.gltf").unwrap();
    let meta = scratch.join("composed.gltf.meta");
    let meta_bytes = std::fs::read(&meta).unwrap();
    let req = redox_editor_ui::AssetSpawnRequest::new(model.clone());
    assert!(crate::app::imported_preview(&req.path).is_none());
    let mut world = redox_ecs::World::new();
    let actor = crate::app::place_asset_preview(&mut world, &req, "Composed", None, Some(&assets));
    let guid = GuidResolver::ensure(&mut world, actor);
    let base = Transform {
        translation: Vec3::new(0.25, -0.125, 0.0),
        rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_6),
        scale: Vec3::new(0.875, 0.75, 0.5),
    };
    world.add_component(actor, base);
    let mut translation = TranslationXTrack::default();
    assert!(translation.set_duration(1.5));
    for (time, val) in [(0.0,0.0),(0.375,0.1875),(1.0,0.5)] {
        assert!(translation.set_axis_key(X, None, time, val));
    }
    let mut scale = ScaleXTrack::default();
    assert!(scale.set_duration(0.5));
    assert!(scale.set_key(None, 0.0, 0.5));
    assert!(scale.set_key(None, 0.5, 2.0));
    let mut yaw = LocalYawTrack::default();
    assert!(yaw.set_duration(0.75));
    assert!(yaw.set_key(None, 0.0, 0.0));
    assert!(yaw.set_key(None, 0.75, 90.0));
    world.add_component(actor, translation.clone());
    world.add_component(actor, scale.clone());
    world.add_component(actor, yaw.clone());
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);

    let local_nodes = [
        Mat4::from_scale_rotation_translation(Vec3::splat(0.5), Quat::IDENTITY, Vec3::new(-0.5, -0.75, 0.0)),
        Mat4::from_scale_rotation_translation(Vec3::splat(0.5), Quat::IDENTITY, Vec3::new(-1.4, 0.75, 0.0)),
        Mat4::from_scale_rotation_translation(Vec3::splat(0.375), Quat::IDENTITY, Vec3::new(1.3, 0.75, 0.0)),
    ];
    let authored = Transform {
        translation: Vec3::new(0.1875, -0.125, 0.0),
        rotation: base.rotation * Quat::from_rotation_y(std::f32::consts::FRAC_PI_4),
        scale: Vec3::new(1.625, 0.75, 0.5),
    };
    let mut render = |world: &redox_ecs::World, assets: &redox_asset::AssetRegistry, preview: bool, expect: Transform| {
        let mut draws = if preview {
            crate::render_entities::collect_editor_viewport_draws(world)
        } else {
            crate::render_entities::collect_viewport_draws(world)
        };
        assert_eq!(draws.len(), 1);
        assert!(draws[0].transform.translation.abs_diff_eq(expect.translation, 1e-6));
        assert!(draws[0].transform.rotation.abs_diff_eq(expect.rotation, 1e-6));
        assert!(draws[0].transform.scale.abs_diff_eq(expect.scale, 1e-6));
        crate::render_entities::resolve_project_draws(&mut draws, assets);
        let reference = draws[0].mesh_ref.as_ref().unwrap();
        assert_eq!(reference.guid.as_deref(), Some(asset_guid.to_string().as_str()));
        assert_eq!(reference.path.as_deref(), Some("composed.gltf"));
        host.render(&camera, &draws, None, ViewportShading::Unlit, Some(&scratch), None, Some(world));
        assert!(!host.renderer.as_ref().unwrap().vg_use_vis_path, "Classic path only");
        assert!(host.mesh_cache.missing_entities().is_empty(), "{:?}", host.mesh_cache.missing_entities());
        let parts = &host.object_scratch[1..]; // ground is a separate draw
        assert_eq!(parts.len(), 3, "the active glTF supplies three real draw parts");
        assert_eq!(parts[0].mesh_index, parts[2].mesh_index, "shared glTF mesh is reused");
        assert_ne!(parts[0].mesh_index, parts[1].mesh_index);
        let parent = Mat4::from_scale_rotation_translation(expect.scale, expect.rotation, expect.translation);
        for (part, node) in parts.iter().zip(local_nodes) {
            assert!(!part.deforms, "authored preview does not rewrite static geometry");
            assert!(part.model_matrix.abs_diff_eq(parent * node, 1e-5), "bad node composition: {:?}", part.model_matrix);
        }
        let centers = std::array::from_fn::<_, 3, _>(|i| parts[i].model_matrix.w_axis.truncate());
        host.screenshot_to_png(&png).unwrap();
        let image = image::open(&png).unwrap().to_rgba8();
        let colors = image.pixels().fold([0_usize; 3], |mut rgb, px| {
            for c in 0..3 {
                if px[c] > 170 && px[(c+1)%3] < 15 && px[(c+2)%3] < 15 { rgb[c] += 1; }
            }
            rgb
        });
        assert!(colors[0] > 30 && colors[2] > 30, "real red and blue imported surfaces: {colors:?}");
        assert_eq!(colors[1], 0, "inactive green scene cannot leak");
        (image, colors, centers)
    };
    let base_frame = render(&world, &assets, false, base);

    // Drive the same controls used by the single-actor Inspector and keep all
    // asset/scene operations on the ordinary editor entry points.
    type Widgets = (redox_editor_ui::translation_track::TrackWidgets,
        redox_editor_ui::scale_track::ScaleTrackWidgets, redox_editor_ui::local_yaw_track::YawTrackWidgets);
    let mut undo = UndoStack::default();
    let context = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = Widgets::default();
        let mut output = context.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets.0 = redox_editor_ui::translation_track::show(ui, world, actor, undo);
            widgets.1 = redox_editor_ui::scale_track::show(ui, world, actor, undo);
            widgets.2 = redox_editor_ui::local_yaw_track::show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };
    let activate = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor| {
        let view = frame(world, undo, actor, vec![]);
        let view = click(world, undo, actor, view.0.preview.unwrap());
        let view = click(world, undo, actor, view.0.key_nav[1].unwrap());
        let view = click(world, undo, actor, view.1.preview.unwrap());
        let view = click(world, undo, actor, view.1.follow_translation.unwrap());
        let view = click(world, undo, actor, view.2.preview.unwrap());
        let view = click(world, undo, actor, view.2.follow_translation.unwrap());
        assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.375);
        assert_eq!(view.1.sampled_time, Some(0.375));
        assert_eq!(view.2.sampled_time, Some(0.375));
        assert!(undo.entries().is_empty() && !undo.is_dirty());
    };
    activate(&mut world, &mut undo, actor);
    let posed_frame = render(&world, &assets, true, authored);
    assert_ne!(posed_frame.0, base_frame.0);
    assert_eq!(render(&world, &assets, false, base), base_frame, "non-preview draws remain byte-exact");
    assert_eq!(world.get_component::<Transform>(actor), Some(&base));

    let saved = scratch.join("composed.scene.ron");
    SceneDocument::new("Composed static glTF").save_as(&saved, &registry, &mut world).unwrap();
    let scene = std::fs::read_to_string(&saved).unwrap();
    assert!(scene.contains(&asset_guid.to_string()) && scene.contains("composed.gltf"));
    assert!(!scene.contains(scratch.to_str().unwrap()));
    assert!(!scene.contains("follow_translation") && !scene.contains("ScaleXPreview") && !scene.contains("LocalYawPreview"));

    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved, &registry, &mut reopened, &scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened, guid).unwrap();
    let refs = reopened.get_component::<AssetRefs>(actor).unwrap();
    let mesh = refs.get("MeshHandle").unwrap();
    assert_eq!(mesh.guid.as_deref(), Some(asset_guid.to_string().as_str()));
    assert_eq!(mesh.path.as_deref(), Some("composed.gltf"));
    assert_eq!(reopened.get_component::<Transform>(actor), Some(&base));
    assert_eq!(reopened.get_component::<TranslationXTrack>(actor), Some(&translation));
    assert_eq!(reopened.get_component::<ScaleXTrack>(actor), Some(&scale));
    assert_eq!(reopened.get_component::<LocalYawTrack>(actor), Some(&yaw));
    assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
    assert!(reopened.get_component::<ScaleXPreview>(actor).is_none());
    assert!(reopened.get_component::<LocalYawPreview>(actor).is_none());
    let (fresh_assets, _) = redox_asset::AssetRegistry::scan_read_only(&scratch).unwrap();
    assert_eq!(fresh_assets.guid_of("composed.gltf"), Some(asset_guid));
    assert_eq!(render(&reopened, &fresh_assets, true, base), base_frame);
    activate(&mut reopened, &mut undo, actor);
    let reopened_frame = render(&reopened, &fresh_assets, true, authored);
    assert_eq!(reopened_frame, posed_frame);
    if let Some(dir) = std::env::var_os("REDOX_COMPOSED_GLTF_FRAMES") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        base_frame.0.save(dir.join("Classic_Base.png")).unwrap();
        posed_frame.0.save(dir.join("Classic_Authored.png")).unwrap();
        reopened_frame.0.save(dir.join("Classic_Reopened.png")).unwrap();
    }
    assert_eq!(std::fs::read(&model).unwrap(), asset_bytes);
    assert_eq!(std::fs::read(&meta).unwrap(), meta_bytes);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Classic glTF authored .375: base colors {:?}, posed {:?}, posed node origins {:?}; exact asset/meta bytes, same GUIDs, Classic and identical pixels after reopening, non-preview path retains base.",
        base_frame.1, posed_frame.1, posed_frame.2);
}

#[test]
fn registered_skinned_gltf_composes_authored_actor_and_independent_bone_times() {
    use redox_math::{Aabb, Quat};
    use redox_editor_core::{GuidResolver, UndoStack, local_yaw_track::{LocalYawPreview, LocalYawTrack},
        markers::SceneAnimationPreview, preview_transport::SkinPreviewTransport,
        scale_track::{ScaleXPreview, ScaleXTrack},
        translation_track::{TranslationXPreview, TranslationXTrack}};
    use redox_editor_scene::SceneDocument;
    use redox_scene::AssetRefs;

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let scratch = std::env::temp_dir().join(format!("redox-skin-composed-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");

    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 5.5), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };

    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
    let model = scratch.join("composed-skin.gltf");
    let model_bytes = std::fs::read(fixtures.join("two_bone_translation_loose.gltf")).unwrap();
    let bin = scratch.join("Lift.bin");
    let bin_bytes = std::fs::read(fixtures.join("Lift.bin")).unwrap();
    std::fs::write(&model, &model_bytes).unwrap();
    std::fs::write(&bin, &bin_bytes).unwrap();
    let (assets, _) = redox_asset::AssetRegistry::scan(&scratch).unwrap();
    let asset_guid = assets.guid_of("composed-skin.gltf").unwrap().to_string();
    let files = [model.clone(), bin, scratch.join("composed-skin.gltf.meta"), scratch.join("Lift.bin.meta")];
    let unchanged = files.each_ref().map(|p| std::fs::read(p).ok());

    let req = redox_editor_ui::AssetSpawnRequest::new(model);
    let catalog = crate::app::imported_preview(&req.path).unwrap();
    assert_eq!(catalog.0, vec![("Lift".to_string(), 1.0)]);
    let mut world = redox_ecs::World::new();
    let a = crate::app::place_asset_preview(&mut world, &req, "A", Some(catalog.clone()), Some(&assets));
    let b = crate::app::place_asset_preview(&mut world, &req, "B", Some(catalog), Some(&assets));
    let guids = [a,b].map(|actor| GuidResolver::ensure(&mut world, actor));
    let base = Transform { translation: Vec3::new(-1.5, -0.125, 0.0),
        rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_6),
        scale: Vec3::new(0.9, 0.75, 0.5) };
    let other = Transform { translation: Vec3::new(1.5, -0.125, 0.0), ..Transform::IDENTITY };
    world.add_component(a, base);
    world.add_component(b, other);
    for (actor, t) in [(a,0.75),(b,0.25)] {
        world.get_component_mut::<SceneAnimationPreview>(actor).unwrap().time = t;
    }
    let mut translation = TranslationXTrack::default();
    for (t,x) in [(0.0,-1.5),(0.375,-1.375),(1.0,-1.15)] {
        assert!(translation.set_key(None,t,x));
    }
    let mut scale = ScaleXTrack::default();
    assert!(scale.set_duration(0.5));
    assert!(scale.set_key(None,0.0,0.75));
    assert!(scale.set_key(None,0.5,1.25));
    let mut yaw = LocalYawTrack::default();
    assert!(yaw.set_duration(0.75));
    assert!(yaw.set_key(None,0.0,0.0));
    assert!(yaw.set_key(None,0.75,60.0));
    world.add_component(a, translation.clone());
    world.add_component(a, scale.clone());
    world.add_component(a, yaw.clone());
    let authored = Transform { translation: Vec3::new(-1.375,-0.125,0.0),
        rotation: base.rotation * Quat::from_rotation_y(std::f32::consts::FRAC_PI_6),
        scale: Vec3::new(1.125,0.75,0.5) };
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);

    let mut render = |world: &redox_ecs::World, assets: &redox_asset::AssetRegistry, preview: bool,
                      actors: [redox_ecs::Entity; 2], states: [(Transform,f32); 2]| {
        let mut draws = if preview { crate::render_entities::collect_editor_viewport_draws(world) }
            else { crate::render_entities::collect_viewport_draws(world) };
        crate::render_entities::resolve_project_draws(&mut draws, assets);
        assert!(draws.iter().all(|d| d.mesh_ref.as_ref().and_then(|r| r.guid.as_deref()) == Some(asset_guid.as_str())));
        host.render(&camera, &draws, None, ViewportShading::Unlit, Some(&scratch), None, Some(world));
        assert!(!host.renderer.as_ref().unwrap().vg_use_vis_path);
        assert!(host.mesh_cache.missing_entities().is_empty(), "{:?}", host.mesh_cache.missing_entities());
        let parts = &host.object_scratch[1..];
        assert_eq!(parts.len(), 2);
        let mut slots = Vec::new();
        for (actor,(transform,bone_t)) in actors.into_iter().zip(states) {
            let part = parts.iter().find(|p| p.id == actor.id()).unwrap();
            assert!(part.deforms && part.pose_version != 0);
            let model = Mat4::from_scale_rotation_translation(transform.scale, transform.rotation, transform.translation);
            assert!(part.model_matrix.abs_diff_eq(model, 1e-5), "actor transform must be applied once");
            let local = Aabb { min: Vec3::new(-1.1,-0.3,0.0), max: Vec3::new(1.1,0.3+bone_t,0.0) };
            let expected = local.transform(model);
            assert!(part.bounds.min.abs_diff_eq(expected.min, 1e-5) && part.bounds.max.abs_diff_eq(expected.max, 1e-5),
                "bone pose/local bounds must precede the actor matrix exactly once: {:?} vs {expected:?}", part.bounds);
            slots.push(part.mesh_index);
        }
        assert_ne!(slots[0], slots[1], "instances must have separate deformable mesh slots");
        host.screenshot_to_png(&png).unwrap();
        let image = image::open(&png).unwrap().to_rgba8();
        let counts = image.enumerate_pixels().fold([0_usize;2], |mut counts,(x,_,p)| {
            if p[0]>170 && p[1]<15 && p[2]<15 { counts[usize::from(x>=48)] += 1; }
            counts
        });
        assert!(counts.into_iter().all(|n| n>30), "real red geometry on both halves: {counts:?}");
        image
    };
    let turn_skin_off = |world: &mut redox_ecs::World| {
        let saved = world.get_component::<SceneAnimationPreview>(a).unwrap();
        let mut clock = SkinPreviewTransport::new(saved);
        clock.time = 0.0;
        world.add_component(a,clock);
    };
    turn_skin_off(&mut world);
    let rest = render(&world,&assets,false,[a,b],[(base,0.0),(other,0.25)]);
    world.remove_component::<SkinPreviewTransport>(a);
    let skin_only = render(&world,&assets,false,[a,b],[(base,0.75),(other,0.25)]);

    type Widgets = (redox_editor_ui::translation_track::TrackWidgets,
        redox_editor_ui::scale_track::ScaleTrackWidgets, redox_editor_ui::local_yaw_track::YawTrackWidgets);
    let mut undo = UndoStack::default();
    let context = egui::Context::default();
    let frame = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, events| {
        let mut widgets = Widgets::default();
        let mut output = context.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            widgets.0 = redox_editor_ui::translation_track::show(ui, world, actor, undo);
            widgets.1 = redox_editor_ui::scale_track::show(ui, world, actor, undo);
            widgets.2 = redox_editor_ui::local_yaw_track::show(ui, world, actor, undo);
        });
        output.textures_delta.clear();
        widgets
    };
    let click = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor, rect: egui::Rect| {
        let pos = rect.center();
        let event = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        frame(world, undo, actor, vec![egui::Event::PointerMoved(pos), event(true)]);
        frame(world, undo, actor, vec![event(false)]);
        frame(world, undo, actor, vec![])
    };
    let activate = |world: &mut redox_ecs::World, undo: &mut UndoStack, actor| {
        let view = frame(world, undo, actor, vec![]);
        let view = click(world, undo, actor, view.0.preview.unwrap());
        let view = click(world, undo, actor, view.0.key_nav[1].unwrap());
        let view = click(world, undo, actor, view.1.preview.unwrap());
        let view = click(world, undo, actor, view.1.follow_translation.unwrap());
        let view = click(world, undo, actor, view.2.preview.unwrap());
        let view = click(world, undo, actor, view.2.follow_translation.unwrap());
        assert_eq!(world.get_component::<TranslationXPreview>(actor).unwrap().time, 0.375);
        assert_eq!(view.1.sampled_time, Some(0.375));
        assert_eq!(view.2.sampled_time, Some(0.375));
        assert!(undo.entries().is_empty() && !undo.is_dirty());
    };

    activate(&mut world, &mut undo, a);
    turn_skin_off(&mut world);
    let property_only = render(&world,&assets,true,[a,b],[(authored,0.0),(other,0.25)]);
    world.remove_component::<SkinPreviewTransport>(a);
    let both = render(&world,&assets,true,[a,b],[(authored,0.75),(other,0.25)]);
    assert_ne!(both,rest);
    assert_ne!(both,skin_only);
    assert_ne!(both,property_only);
    for frame in [&rest,&skin_only,&property_only] {
        assert!(frame.enumerate_pixels().filter(|(x,_,_)| *x>=48)
            .all(|(x,y,p)| p == both.get_pixel(x,y)), "A cannot alter B pixels");
    }

    let saved = scratch.join("composed-skin.scene.ron");
    SceneDocument::new("Composed skinned glTF").save_as(&saved,&registry,&mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved,&registry,&mut reopened,&scratch).unwrap();
    let actors = guids.map(|id| GuidResolver::resolve(&reopened,id).unwrap());
    for (actor,t,transform) in [(actors[0],0.75,base),(actors[1],0.25,other)] {
        let marker = reopened.get_component::<SceneAnimationPreview>(actor).unwrap();
        assert_eq!((marker.clip.as_str(),marker.time),("Lift",t));
        assert_eq!(reopened.get_component::<Transform>(actor),Some(&transform));
        assert!(reopened.get_component::<TranslationXPreview>(actor).is_none());
        assert!(reopened.get_component::<ScaleXPreview>(actor).is_none());
        assert!(reopened.get_component::<LocalYawPreview>(actor).is_none());
        let reference = reopened.get_component::<AssetRefs>(actor).unwrap().get("MeshHandle").unwrap();
        assert_eq!((reference.guid.as_deref(),reference.path.as_deref()),(Some(asset_guid.as_str()),Some("composed-skin.gltf")));
    }
    assert_eq!(reopened.get_component::<TranslationXTrack>(actors[0]),Some(&translation));
    assert_eq!(reopened.get_component::<ScaleXTrack>(actors[0]),Some(&scale));
    assert_eq!(reopened.get_component::<LocalYawTrack>(actors[0]),Some(&yaw));
    let (fresh_assets, _) = redox_asset::AssetRegistry::scan_read_only(&scratch).unwrap();
    assert_eq!(render(&reopened,&fresh_assets,true,actors,[(base,0.75),(other,0.25)]),skin_only);
    activate(&mut reopened,&mut undo,actors[0]);
    let reopened_frame = render(&reopened,&fresh_assets,true,actors,[(authored,0.75),(other,0.25)]);
    assert_eq!(reopened_frame,both);
    assert_eq!(files.each_ref().map(|p| std::fs::read(p).ok()),unchanged);
    if let Some(dir) = std::env::var_os("REDOX_COMPOSED_SKIN_FRAMES") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name,img) in [("Rest",&rest),("Skin_Only",&skin_only),("Authored_Only",&property_only),("Combined",&both),("Reopened",&reopened_frame)] {
            img.save(dir.join(format!("{name}.png"))).unwrap();
        }
    }
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
    eprintln!("Skinned glTF: A Lift .75 + authored .375, B Lift .25, independent slots/right-side pixels; bone then actor matrix once, four control poses, stable glTF/BIN/meta/GUID and exact reopened Vulkan.");
}

#[test]
fn skinned_gltf_ignores_mesh_node_trs_but_retains_actor_and_joint_pose() {
    use redox_editor_core::markers::SceneAnimationPreview;
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let scratch = std::env::temp_dir().join(format!("redox-gltf-skin-node-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");

    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.5), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };

    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
    let file = "two_bone_nonidentity_mesh_node.gltf";
    let mesh = scratch.join(file);
    let imported_bytes = std::fs::read(fixtures.join(file)).unwrap();
    let bin = std::fs::read(fixtures.join("Lift.bin")).unwrap();
    std::fs::write(&mesh,&imported_bytes).unwrap();
    std::fs::write(scratch.join("Lift.bin"),&bin).unwrap();
    let (assets, _) = redox_asset::AssetRegistry::scan(&scratch).unwrap();
    let req = redox_editor_ui::AssetSpawnRequest::new(mesh.clone());
    let control = crate::app::imported_preview(&req.path);
    let mut world = redox_ecs::World::new();
    let actor = crate::app::place_asset_preview(&mut world,&req,"Nonidentity Strip",control.clone(),Some(&assets));
    let actor_pose = Transform { translation: Vec3::new(0.25,-0.25,0.0), ..Transform::IDENTITY };
    world.add_component(actor, actor_pose);
    // Even an explicit saved preview must not silently fall back to a
    // misplaced static mesh. Record ordinary catalog availability separately.
    let mut measure = |t| {
        world.add_component(actor, SceneAnimationPreview { clip: "Lift".into(), time: t });
        let mut draws = crate::render_entities::collect_editor_viewport_draws(&world);
        crate::render_entities::resolve_project_draws(&mut draws,&assets);
        host.render(&camera,&draws,None,ViewportShading::Unlit,Some(&scratch),None,Some(&world));
        assert!(!host.renderer.as_ref().unwrap().vg_use_vis_path);
        assert_eq!(host.object_scratch.len(),2);
        let part = host.object_scratch[1].clone();
        host.screenshot_to_png(&png).unwrap();
        let image = image::open(&png).unwrap().to_rgba8();
        let mask: Vec<_> = image.enumerate_pixels().filter_map(|(x,y,p)| {
            (p[0]>170 && p[1]<15 && p[2]<15).then_some((x,y))
        }).collect();
        assert!(!mask.is_empty(), "baseline and fixed frames must show geometry");
        let mean = mask.iter().map(|&(_,y)| y as f32).sum::<f32>() / mask.len() as f32;
        (part,image,mean,host.mesh_cache.missing_entities().clone())
    };
    let rest = measure(0.0);
    let posed = measure(0.75);
    if let Some(dir) = std::env::var_os("REDOX_SKIN_NODE_FRAMES") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        rest.1.save(dir.join("Rest.png")).unwrap();
        posed.1.save(dir.join("Lift_075.png")).unwrap();
    }
    eprintln!("Skinned mesh-node TRS: catalog={} deform={}/{} matrix={:?} bounds={:?} -> {:?}; red mean Y={:.3}->{:.3}; diagnostic={:?}",
        control.is_some(),rest.0.deforms,posed.0.deforms,posed.0.model_matrix,rest.0.bounds,posed.0.bounds,
        rest.2,posed.2,posed.3);
    assert!(control.is_some(), "ordinary asset placement must discover Lift");
    assert!(rest.0.deforms && posed.0.deforms);
    assert!(rest.3.is_empty() && posed.3.is_empty());
    let expected_model = Mat4::from_translation(actor_pose.translation);
    for part in [&rest.0,&posed.0] { assert!(part.model_matrix.abs_diff_eq(expected_model,1e-6)); }
    assert!(posed.0.bounds.min.abs_diff_eq(Vec3::new(-0.85,-0.55,0.0),1e-5));
    assert!(posed.0.bounds.max.abs_diff_eq(Vec3::new(1.35,0.80,0.0),1e-5));
    assert!(rest.0.bounds.max.abs_diff_eq(Vec3::new(1.35,0.05,0.0),1e-5));
    assert_ne!(rest.1,posed.1);
    assert!(rest.2 - posed.2 > 3.0, "visible Lift must shift part of the red image");
    assert_eq!(std::fs::read(mesh).unwrap(), imported_bytes);
    assert_eq!(std::fs::read(scratch.join("Lift.bin")).unwrap(), bin);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
}

#[test]
fn active_gltf_scene_keeps_inactive_skin_out_of_catalog_and_classic_draws() {
    use redox_editor_core::{GuidResolver, markers::SceneAnimationPreview};
    use redox_editor_scene::SceneDocument;
    use redox_editor_ui::SkinPreviewClips;
    use redox_scene::AssetRefs;
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let scratch = std::env::temp_dir().join(format!("redox-gltf-active-scene-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = scratch.join("frame.png");

    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.5), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };


    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
    let file = "static_or_lift_two_scenes.gltf";
    let mesh = scratch.join(file);
    let static_bytes = std::fs::read(fixtures.join(file)).unwrap();
    let binary = std::fs::read(fixtures.join("Lift.bin")).unwrap();
    std::fs::write(&mesh,&static_bytes).unwrap();
    std::fs::write(scratch.join("Lift.bin"),&binary).unwrap();
    let (assets, _) = redox_asset::AssetRegistry::scan(&scratch).unwrap();
    let asset_guid = assets.guid_of(file).unwrap().to_string();
    let meta = scratch.join(format!("{file}.meta"));
    let meta_bytes = std::fs::read(&meta).unwrap();
    let req = redox_editor_ui::AssetSpawnRequest::new(mesh.clone());
    let place = |world: &mut redox_ecs::World| {
        let catalog = crate::app::imported_preview(&req.path);
        crate::app::place_asset_preview(world,&req,"Two scenes",catalog,Some(&assets))
    };
    let mut render = |world: &redox_ecs::World| {
        let mut draws = crate::render_entities::collect_editor_viewport_draws(world);
        crate::render_entities::resolve_project_draws(&mut draws,&assets);
        assert_eq!(draws.len(),1);
        assert_eq!(draws[0].mesh_ref.as_ref().unwrap().guid.as_deref(),Some(asset_guid.as_str()));
        host.render(&camera,&draws,None,ViewportShading::Unlit,Some(&scratch),None,Some(world));
        assert!(!host.renderer.as_ref().unwrap().vg_use_vis_path);
        assert_eq!(host.object_scratch.len(),2);
        let object = host.object_scratch[1].clone();
        host.screenshot_to_png(&png).unwrap();
        let image = image::open(&png).unwrap().to_rgba8();
        let mut colors = [0_usize;2];
        for p in image.pixels() {
            if p[0]>170 && p[1]<15 && p[2]<15 { colors[0] += 1; }
            if p[1]>170 && p[0]<15 && p[2]<15 { colors[1] += 1; }
        }
        (image,colors,object,host.mesh_cache.missing_entities().clone())
    };
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut world = redox_ecs::World::new();
    let actor = place(&mut world);
    let guid = GuidResolver::ensure(&mut world,actor);
    assert!(world.get_component::<SkinPreviewClips>(actor).is_none());
    assert!(world.get_component::<SceneAnimationPreview>(actor).is_none());
    let green = render(&world);
    assert!(green.1[0]==0 && green.1[1]>30 && !green.2.deforms && green.3.is_empty());
    assert!(green.2.model_matrix.w_axis.truncate().abs_diff_eq(Vec3::new(0.25,-0.25,0.0),1e-6));
    let saved = scratch.join("static.scene.ron");
    SceneDocument::new("Static selected").save_as(&saved,&registry,&mut world).unwrap();
    let mut reopened = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved,&registry,&mut reopened,&scratch).unwrap();
    let actor = GuidResolver::resolve(&reopened,guid).unwrap();
    let check_ref = |world: &redox_ecs::World, actor| {
        let mesh = world.get_component::<AssetRefs>(actor).unwrap().get("MeshHandle").unwrap();
        assert_eq!((mesh.guid.as_deref(),mesh.path.as_deref()),(Some(asset_guid.as_str()),Some(file)));
    };
    check_ref(&reopened,actor);
    assert!(reopened.get_component::<SkinPreviewClips>(actor).is_none());
    assert_eq!(render(&reopened).0,green.0);
    assert_eq!(std::fs::read(&mesh).unwrap(),static_bytes);

    // Keep path, GUID, meshes, binary, and hierarchy identical. Change
    // only the glTF top-level scene index.
    let rig_bytes = String::from_utf8(static_bytes.clone()).unwrap().replacen(r#""scene":0"#, r#""scene":1"#, 1).into_bytes();
    assert_ne!(rig_bytes,static_bytes);
    std::fs::write(&mesh,&rig_bytes).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let mut rig_world = redox_ecs::World::new();
    let rig = place(&mut rig_world);
    let rig_guid = GuidResolver::ensure(&mut rig_world,rig);
    check_ref(&rig_world,rig);
    assert_eq!(rig_world.get_component::<SkinPreviewClips>(rig).unwrap().0,vec![("Lift".into(),1.0)]);
    rig_world.get_component_mut::<SceneAnimationPreview>(rig).unwrap().time = 0.75;
    crate::app::sync_preview_catalog(&mut rig_world,rig,&assets);
    let red = render(&rig_world);
    assert!(red.1[0]>30 && red.1[1]==0 && red.2.deforms && red.3.is_empty());
    assert!((red.2.bounds.max.y-1.05).abs()<1e-5);
    let saved_rig = scratch.join("rig.scene.ron");
    SceneDocument::new("Rig selected").save_as(&saved_rig,&registry,&mut rig_world).unwrap();
    let mut live = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved_rig,&registry,&mut live,&scratch).unwrap();
    let rig = GuidResolver::resolve(&live,rig_guid).unwrap();
    check_ref(&live,rig);
    crate::app::sync_preview_catalog(&mut live,rig,&assets);
    assert_eq!(live.get_component::<SceneAnimationPreview>(rig).unwrap().time,0.75);
    assert_eq!(render(&live).0,red.0);

    // A valid scene-index change back to Static is not a broken reimport.
    // The old Lift pose remains authoring data, but cannot paint or appear
    // in the Inspector when its rig is outside the active source scene.
    std::fs::write(&mesh,&static_bytes).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    crate::app::sync_preview_catalog(&mut live,rig,&assets);
    let stale_catalog = live.get_component::<SkinPreviewClips>(rig).is_some();
    let returned = render(&live);
    if let Some(dir) = std::env::var_os("REDOX_ACTIVE_SCENE_FRAMES") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        green.0.save(dir.join("Static.png")).unwrap();
        red.0.save(dir.join("Rig_Lift_075.png")).unwrap();
        returned.0.save(dir.join("Return_to_Static.png")).unwrap();
    }
    eprintln!("Selected scene static {:?}/animated {:?}/returned {:?}, returned deforms={} stale catalog={} diagnostic={:?}",
        green.1,red.1,returned.1,returned.2.deforms,stale_catalog,returned.3);
    assert!(!stale_catalog, "valid scene change must withdraw inactive catalog");
    assert!(!returned.2.deforms && returned.3.is_empty());
    assert_eq!(returned.0,green.0);
    assert_eq!(live.get_component::<SceneAnimationPreview>(rig).unwrap().time,0.75);
    check_ref(&live,rig);
    assert_eq!(std::fs::read(&mesh).unwrap(),static_bytes);
    assert_eq!(std::fs::read(scratch.join("Lift.bin")).unwrap(),binary);
    assert_eq!(std::fs::read(meta).unwrap(),meta_bytes);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
}

#[test]
fn mixed_gltf_classic_deforms_only_the_skinned_occurrence() {
    use redox_editor_core::{GuidResolver, markers::SceneAnimationPreview};
    use redox_editor_scene::SceneDocument;
    use redox_editor_ui::SkinPreviewClips;
    use redox_scene::AssetRefs;
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device, queue, &adapter, 96, 96);
    let scratch = std::env::temp_dir().join(format!("redox-gltf-mixed-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let root = scratch.as_path();
    let camera = EditorCamera { eye: Vec3::new(0.0, 0.0, 4.5), pitch: 0.0,
        viewport_size: (96, 96), ..Default::default() };
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../redox_asset/tests/data");
    let file = "mixed_static_lift.gltf";
    let mesh = root.join(file);
    let source = std::fs::read(fixtures.join(file)).unwrap();
    let binary = std::fs::read(fixtures.join("Lift.bin")).unwrap();
    std::fs::write(&mesh,&source).unwrap();
    std::fs::write(root.join("Lift.bin"),&binary).unwrap();
    let (assets, _) = redox_asset::AssetRegistry::scan(root).unwrap();
    let asset_guid = assets.guid_of(file).unwrap().to_string();
    let meta = root.join(format!("{file}.meta"));
    let meta_bytes = std::fs::read(&meta).unwrap();
    let req = redox_editor_ui::AssetSpawnRequest::new(mesh.clone());
    let mut world = redox_ecs::World::new();
    let actor = crate::app::place_asset_preview(&mut world,&req,"Mixed",
        crate::app::imported_preview(&req.path),Some(&assets));
    let guid = GuidResolver::ensure(&mut world,actor);
    assert_eq!(world.get_component::<SkinPreviewClips>(actor).unwrap().0,vec![("Lift".into(),1.0)]);
    let transform = world.get_component_mut::<redox_math::Transform>(actor).unwrap();
    transform.translation = Vec3::new(-0.2,0.1,0.0);
    let actor_model = transform.matrix();
    let prop_model = actor_model * Mat4::from_scale_rotation_translation(
        Vec3::new(0.35,0.45,1.0), redox_math::Quat::IDENTITY, Vec3::new(1.25,-0.6,0.0));
    let mut render = |world: &redox_ecs::World, label: &str| {
        let mut draws = crate::render_entities::collect_editor_viewport_draws(world);
        crate::render_entities::resolve_project_draws(&mut draws,&assets);
        assert_eq!(draws.len(),1);
        assert_eq!(draws[0].mesh_ref.as_ref().unwrap().guid.as_deref(),Some(asset_guid.as_str()));
        host.render(&camera,&draws,None,ViewportShading::Unlit,Some(root),None,Some(world));
        assert!(!host.renderer.as_ref().unwrap().vg_use_vis_path);
        assert_eq!(host.object_scratch.len(),3);
        let png = root.join("frame.png");
        host.screenshot_to_png(&png).unwrap();
        let image = image::open(png).unwrap().to_rgba8();
        let mut masks = [Vec::new(),Vec::new()];
        for (x,y,p) in image.enumerate_pixels() {
            if p[0]>170 && p[1]<15 && p[2]<15 { masks[0].push((x,y)); }
            if p[1]>170 && p[0]<15 && p[2]<15 { masks[1].push((x,y)); }
        }
        if let Some(dir) = std::env::var_os("REDOX_MIXED_SKIN_FRAMES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            image.save(dir.join(format!("{label}.png"))).unwrap();
        }
        (image,masks,host.object_scratch[1].clone(),host.object_scratch[2].clone(),
            host.mesh_cache.missing_entities().clone())
    };
    let rest = render(&world,"Rest");
    world.get_component_mut::<SceneAnimationPreview>(actor).unwrap().time = 0.75;
    let lifted = render(&world,"Lift");
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let saved = root.join("mixed.scene.ron");
    SceneDocument::new("Mixed").save_as(&saved,&registry,&mut world).unwrap();
    let mut live = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved,&registry,&mut live,root).unwrap();
    let reopened = GuidResolver::resolve(&live,guid).unwrap();
    let reference = live.get_component::<AssetRefs>(reopened).unwrap().get("MeshHandle").unwrap();
    assert_eq!((reference.guid.as_deref(),reference.path.as_deref()),(Some(asset_guid.as_str()),Some(file)));
    crate::app::sync_preview_catalog(&mut live,reopened,&assets);
    assert_eq!(live.get_component::<SkinPreviewClips>(reopened).unwrap().0,vec![("Lift".into(),1.0)]);
    assert_eq!(live.get_component::<SceneAnimationPreview>(reopened).unwrap().time,0.75);
    let reloaded = render(&live,"Reopened");
    eprintln!("Rest red/green={:?}, lift={:?}, reopen={:?}, prop deforms={} {:?}, rig deforms={} {:?}, bounds {:?} -> {:?}",
        rest.1.each_ref().map(Vec::len),lifted.1.each_ref().map(Vec::len),reloaded.1.each_ref().map(Vec::len),
        lifted.2.deforms,lifted.2.model_matrix,lifted.3.deforms,lifted.3.model_matrix,rest.3.bounds,lifted.3.bounds);
    assert_eq!(reloaded.0,lifted.0);
    assert!(rest.4.is_empty() && lifted.4.is_empty() && reloaded.4.is_empty());
    assert!(!rest.2.deforms && !lifted.2.deforms);
    assert!(lifted.2.model_matrix.abs_diff_eq(prop_model,1e-6));
    assert!(rest.1[1].len()>20 && rest.1[1]==lifted.1[1]);
    assert!(rest.3.deforms && lifted.3.deforms, "active rig must deform even with a separate prop");
    assert!(lifted.3.model_matrix.abs_diff_eq(actor_model,1e-6));
    assert!((rest.3.bounds.max.y-0.4).abs()<1e-6);
    assert!((lifted.3.bounds.max.y-1.15).abs()<1e-6);
    assert!(rest.1[0].len()>30 && lifted.1[0].len()>30 && rest.1[0]!=lifted.1[0]);
    assert_eq!(std::fs::read(&mesh).unwrap(),source);
    assert_eq!(std::fs::read(root.join("Lift.bin")).unwrap(),binary);
    assert_eq!(std::fs::read(meta).unwrap(),meta_bytes);
    let renamed = String::from_utf8(source.clone()).unwrap().replace(r#""name":"Lift""#,r#""name":"LiftRenamed""#);
    std::fs::write(&mesh,&renamed).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    crate::app::sync_preview_catalog(&mut live,reopened,&assets);
    assert_eq!(live.get_component::<SkinPreviewClips>(reopened).unwrap().0,vec![("LiftRenamed".into(),1.0)]);
    assert_eq!(live.get_component::<SceneAnimationPreview>(reopened).unwrap().clip,"Lift");
    let missing = render(&live,"RenamedWhilePaused");
    assert_eq!(missing.1[1],rest.1[1]);
    assert_eq!(missing.0,rest.0,"valid rename must not leave the old animated pose displayed");
    let selected = live.get_component_mut::<SceneAnimationPreview>(reopened).unwrap();
    selected.clip = "LiftRenamed".into();
    let renamed_frame = render(&live,"RenamedSelected");
    assert_eq!(renamed_frame.0,lifted.0);
    std::fs::write(&mesh,b"{").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    crate::app::sync_preview_catalog(&mut live,reopened,&assets);
    assert_eq!(live.get_component::<SkinPreviewClips>(reopened).unwrap().0,vec![("LiftRenamed".into(),1.0)]);
    assert_eq!(render(&live,"Malformed").0,lifted.0);
    std::fs::write(&mesh,&renamed).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    crate::app::sync_preview_catalog(&mut live,reopened,&assets);
    let repaired = render(&live,"Repaired");
    assert_eq!(repaired.0,lifted.0);
    assert!(repaired.4.is_empty());
    use redox_editor_core::preview_transport::SkinPreviewTransport;
    let selected = live.get_component::<SceneAnimationPreview>(reopened).unwrap().clone();
    let mut transport = SkinPreviewTransport::new(&selected);
    transport.toggle(1.0);
    live.add_component(reopened,transport);
    redox_editor_ui::skin_preview::advance_previews(&mut live,0.125);
    let running = render(&live,"Playing");
    assert_ne!(running.0,lifted.0);
    std::fs::write(&mesh,&source).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    crate::app::sync_preview_catalog(&mut live,reopened,&assets);
    assert!(!live.get_component::<SkinPreviewTransport>(reopened).unwrap().playing);
    assert_eq!(render(&live,"RenamedWhilePlaying").0,rest.0);
    std::fs::write(&mesh,&renamed).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    crate::app::sync_preview_catalog(&mut live,reopened,&assets);
    assert!(!live.get_component::<SkinPreviewTransport>(reopened).unwrap().playing);
    assert_eq!(render(&live,"RecoveredPaused").0,running.0);
    SceneDocument::new("Renamed").save_as(&saved,&registry,&mut live).unwrap();
    let mut resaved = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved,&registry,&mut resaved,root).unwrap();
    let resolved = GuidResolver::resolve(&resaved,guid).unwrap();
    crate::app::sync_preview_catalog(&mut resaved,resolved,&assets);
    assert_eq!(resaved.get_component::<SceneAnimationPreview>(resolved).unwrap().clip,"LiftRenamed");
    assert_eq!(render(&resaved,"RenamedReopened").0,lifted.0);
    let shorter = renamed.replace(r#""max":[1]"#,r#""max":[0.5]"#);
    let mut shorter_bin = binary.clone();
    shorter_bin[516..520].copy_from_slice(&0.5_f32.to_le_bytes());
    shorter_bin[536..540].copy_from_slice(&0.25_f32.to_le_bytes());
    let saved_pose = resaved.get_component::<SceneAnimationPreview>(resolved).unwrap().clone();
    let mut control = SkinPreviewTransport::new(&saved_pose);
    control.looping = true;
    control.toggle(1.0);
    resaved.add_component(resolved,control);
    std::fs::write(&mesh,&shorter).unwrap();
    std::fs::write(root.join("Lift.bin"),&shorter_bin).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    crate::app::sync_preview_catalog(&mut resaved,resolved,&assets);
    let control = resaved.get_component::<SkinPreviewTransport>(resolved).unwrap();
    let shortened = render(&resaved,"Shortened");
    eprintln!("shorter reload playing={}, playhead={}, saved={}, maxy={}",control.playing,control.time,saved_pose.time,shortened.3.bounds.max.y);
    assert!((shortened.3.bounds.max.y-0.65).abs()<1e-6);
    assert_eq!(shortened.1[1],rest.1[1]);
    assert!(!control.playing && control.looping);
    assert_eq!(control.time,0.5);
    assert_eq!(resaved.get_component::<SceneAnimationPreview>(resolved),Some(&saved_pose));
    SceneDocument::new("Shortened").save_as(&saved,&registry,&mut resaved).unwrap();
    let mut loaded = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved,&registry,&mut loaded,root).unwrap();
    let loaded_id = GuidResolver::resolve(&loaded,guid).unwrap();
    crate::app::sync_preview_catalog(&mut loaded,loaded_id,&assets);
    assert_eq!(loaded.get_component::<SceneAnimationPreview>(loaded_id),Some(&saved_pose));
    assert_eq!(render(&loaded,"ShortenedReopened").0,shortened.0);
    let ctx = egui::Context::default();
    let mut undo = redox_editor_core::UndoStack::default();
    let mut output = ctx.run_ui(Default::default(), |ui| {
        assert!(redox_editor_ui::skin_preview::show(ui,&mut loaded,loaded_id,&mut undo).is_some());
    });
    output.textures_delta.clear();
    let preview = loaded.get_component_mut::<SkinPreviewTransport>(loaded_id).unwrap();
    assert_eq!(preview.time,0.5);
    assert!(!preview.playing && undo.entries().is_empty());
    assert_eq!(render(&loaded,"ReopenedInspector").0,shortened.0);
    loaded.get_component_mut::<SkinPreviewTransport>(loaded_id).unwrap().toggle(0.5);
    redox_editor_ui::skin_preview::advance_previews(&mut loaded,0.25);
    let resumed = render(&loaded,"ShortenedResumed");
    assert!((resumed.3.bounds.max.y-0.525).abs()<1e-6);
    assert_eq!(resumed.1[1],rest.1[1]);
    assert_eq!(loaded.get_component::<SceneAnimationPreview>(loaded_id),Some(&saved_pose));



    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&scratch).unwrap();
}

#[test]
fn inspector_glb_repair_only_replaces_one_missing_mesh_in_classic_viewport() {
    use redox_editor_core::{GuidResolver, UndoStack};
    use redox_editor_scene::SceneDocument;
    use redox_scene::AssetRefs;

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: engine_required_features(&adapter),
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host = RenderHost::new(device,queue,&adapter,96,96);
    let root = std::env::temp_dir().join(format!("redox-glb-repair-{}",std::process::id()));
    std::fs::create_dir_all(&root).unwrap();

    // Real GLB container, one JSON chunk and one BIN chunk with the vertices.
    let mut json = serde_json::to_vec(&serde_json::json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
        "extensionsUsed":["KHR_materials_unlit"],
        "materials":[{"extensions":{"KHR_materials_unlit":{}},"pbrMetallicRoughness":{"baseColorFactor":[1,0,1,1]}}],
        "buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-0.7,-0.5,0],"max":[0.7,0.7,0]}]
    })).unwrap();
    json.resize(json.len().next_multiple_of(4),b' ');
    let mut glb = b"glTF".to_vec();
    for word in [2,(28+json.len()+36) as u32,json.len() as u32,0x4e4f534a] {
        glb.extend(word.to_le_bytes());
    }
    glb.extend(json);
    glb.extend(36_u32.to_le_bytes());
    glb.extend(0x004e4942_u32.to_le_bytes());
    for coordinate in [-0.7_f32,-0.5,0.0,0.7,-0.5,0.0,0.0,0.7,0.0] {
        glb.extend(coordinate.to_le_bytes());
    }
    std::fs::write(root.join("replacement.glb"),&glb).unwrap();
    std::fs::write(root.join("broken.glb"),&glb[..glb.len()-4]).unwrap();
    let (assets,_) = redox_asset::AssetRegistry::scan(&root).unwrap();
    let old = "ffffffffffffffffffffffffffffffff";
    let good = assets.guid_of("replacement.glb").unwrap();
    let broken = assets.guid_of("broken.glb").unwrap();
    let mut registry = redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut source = redox_ecs::World::new();
    let mut guids = Vec::new();
    for x in [-1.25,1.25] {
        let entity = source.spawn();
        source.add_component(entity,redox_math::Transform {
            translation:Vec3::new(x,0.0,0.0),..Default::default()
        });
        source.add_component(entity,redox_render::MeshHandle::default());
        let mut refs = AssetRefs::default();
        refs.set("MeshHandle",Some(old.into()),Some("gone.glb".into()));
        source.add_component(entity,refs);
        guids.push(GuidResolver::ensure(&mut source,entity));
    }
    let saved = root.join("original.scene.ron");
    SceneDocument::new("Original").save_as(&saved,&registry,&mut source).unwrap();
    let original_ron = std::fs::read(&saved).unwrap();
    let mut world = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved,&registry,&mut world,&root).unwrap();
    let target = GuidResolver::resolve(&world,guids[0]).unwrap();
    let peer = GuidResolver::resolve(&world,guids[1]).unwrap();
    let camera = EditorCamera { eye:Vec3::new(0.0,0.0,4.5),pitch:0.0,
        viewport_size:(96,96),..Default::default() };
    let mut render = |world: &redox_ecs::World,label: &str| {
        let mut draws = crate::render_entities::collect_editor_viewport_draws(world);
        crate::render_entities::resolve_project_draws(&mut draws,&assets);
        host.render(&camera,&draws,None,ViewportShading::Unlit,Some(&root),None,Some(world));
        assert!(!host.renderer.as_ref().unwrap().vg_use_vis_path);
        let path = root.join("frame.png");
        host.screenshot_to_png(&path).unwrap();
        let image = image::open(path).unwrap().to_rgba8();
        if let Some(dir) = std::env::var_os("REDOX_GLB_REPAIR_FRAMES") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            image.save(dir.join(format!("{label}.png"))).unwrap();
        }
        let missing: std::collections::BTreeSet<_> = host.mesh_cache.missing_entities().keys().copied().collect();
        (image,missing)
    };
    let ctx = egui::Context::default();
    let mut undo = UndoStack::default();
    let press = |world: &mut redox_ecs::World, undo: &mut UndoStack, choice| {
        let frame = |world: &mut redox_ecs::World,undo: &mut UndoStack,events| {
            let mut rect = egui::Rect::ZERO;
            let mut out = ctx.run_ui(egui::RawInput {events,..Default::default()},|ui| {
                rect = redox_editor_ui::inspector::show_missing_mesh(ui,&registry,world,undo,target,&assets,Some(choice))
                    .map_or(egui::Rect::ZERO,|response| response.rect);
            });
            out.textures_delta.clear();
            rect
        };
        let rect = frame(world,undo,vec![]);
        assert!(rect.width()>0.0);
        let pos = rect.center();
        for pressed in [true,false] {
            frame(world,undo,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton {
                pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE,
            }]);
        }
    };
    let before = render(&world,"Missing");
    assert_eq!(before.1,[target.id(),peer.id()].into_iter().collect());
    press(&mut world,&mut undo,broken);
    assert!(undo.entries().is_empty());
    assert_eq!(render(&world,"Rejected"),before);
    press(&mut world,&mut undo,good);
    assert_eq!(undo.entries().len(),1);
    let now = render(&world,"Repaired");
    assert_eq!(now.1,[peer.id()].into_iter().collect());
    let magenta = |image: &image::RgbaImage| image.pixels().filter(|p| p[0]>170 && p[1]<15 && p[2]>170).count();
    eprintln!("GLB repair Classic Vulkan: magenta pixels {} -> {}, diagnostics {:?} -> {:?}",
        magenta(&before.0),magenta(&now.0),before.1,now.1);
    assert_eq!(magenta(&before.0),0);
    assert!(magenta(&now.0)>30);
    for (x,y,pixel) in before.0.enumerate_pixels().filter(|(x,_,_)| *x>=48) {
        assert_eq!(pixel,now.0.get_pixel(x,y),"peer side unchanged");
    }
    assert!(undo.undo(&mut world,&registry));
    assert_eq!(render(&world,"Undo"),before);
    assert!(undo.redo(&mut world,&registry));
    assert_eq!(render(&world,"Redo"),now);
    assert_eq!(std::fs::read(&saved).unwrap(),original_ron);
    let saved_repaired = root.join("repaired.scene.ron");
    SceneDocument::new("Repaired").save_as(&saved_repaired,&registry,&mut world).unwrap();
    let mut live = redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&saved_repaired,&registry,&mut live,&root).unwrap();
    let repaired = GuidResolver::resolve(&live,guids[0]).unwrap();
    let untouched = GuidResolver::resolve(&live,guids[1]).unwrap();
    for (entity,guid,path) in [(repaired,good.to_string(),"replacement.glb"),(untouched,old.to_owned(),"gone.glb")] {
        let reference = live.get_component::<AssetRefs>(entity).unwrap().get("MeshHandle").unwrap();
        assert_eq!((reference.guid.as_deref(),reference.path.as_deref()),(Some(guid.as_str()),Some(path)));
    }
    let reopened = render(&live,"Reopened");
    assert_eq!(reopened.0,now.0);
    assert_eq!(reopened.1,[untouched.id()].into_iter().collect());
    assert_eq!(std::fs::read(&saved).unwrap(),original_ron);
    assert_eq!(std::fs::read(root.join("replacement.glb")).unwrap(),glb);
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn outliner_duplicate_glb_has_independent_classic_tint_with_world_positions() {
    verify_outliner_duplicate_glb_tint(false, false);
}

#[test]
fn outliner_duplicate_glb_preserves_texture_with_independent_classic_tint() {
    verify_outliner_duplicate_glb_tint(true, false);
}

#[test]
fn outliner_duplicate_glb_preserves_mask_with_independent_classic_tint() {
    verify_outliner_duplicate_glb_tint(true, true);
}

fn verify_outliner_duplicate_glb_tint(textured: bool, masked: bool) {
    use redox_editor_core::{EditorContext,GuidResolver,UndoCommand};
    use redox_reflect::Reflect;
    use redox_editor_scene::SceneDocument;
    use redox_render::systems::{MaterialHandle,MaterialParamOverride,MaterialParamOverrides};
    use redox_scene::AssetRefs;
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter)=pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
        assert!(std::env::var_os("REDOX_REQUIRE_GPU").is_none());
        return;
    };
    let (device,queue)=pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features:engine_required_features(&adapter),
        required_limits:redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    })).unwrap();
    let scope=device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut host=RenderHost::new(device,queue,&adapter,96,96);
    let root=std::env::temp_dir().join(format!("redox-duplicate-classic-{}-{textured}-{masked}",std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let glb: &[u8] = if masked {
        include_bytes!("../../../redox_asset/tests/data/masked_texture_duplicate.glb")
    } else if textured {
        include_bytes!("../../../redox_asset/tests/data/two_material_textured_duplicate.glb")
    } else {
        include_bytes!("../../../redox_asset/tests/data/two_material_duplicate.glb")
    };
    let template=include_str!("../../../../assets/materials/example_tint.matgraph");
    let materials=[("a.matgraph",template.replace("example_tint","a")),
        ("b.matgraph",template.replace("example_tint","b").replace("0.8, 0.4, 0.2","0.1, 0.2, 0.9"))];
    std::fs::write(root.join("shared.glb"),glb).unwrap();
    for (name,bytes) in &materials {std::fs::write(root.join(name),bytes).unwrap();}
    let (assets,_)=redox_asset::AssetRegistry::scan(&root).unwrap();
    for (name,_) in &materials {
        let guid = assets.guid_of(name).unwrap();
        let doc = redox_editor_assets::MaterialDocument::open(root.join(name),Some(guid)).unwrap();
        host.renderer.as_mut().unwrap().register_material_graph(
            redox_render::material::MaterialGraphId(redox_editor_assets::graph_id_for_guid(guid)), doc.graph);
    }
    let mut registry=redox_reflect::TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let core=EditorContext::new(registry);
    let (branch,original)={
        let mut world=core.world.lock();
        let branch=world.spawn();
        world.add_component(branch,redox_math::Transform {translation:Vec3::new(-0.65,0.2,0.0),rotation:redox_math::Quat::from_rotation_z(0.25),..Default::default()});
        GuidResolver::ensure(&mut world,branch);
        let mut originals=Vec::new();
        for (i,(y,color)) in [(-0.65,[1.,0.,0.,1.]),(0.45,[0.,0.,1.,1.])].into_iter().enumerate() {
            let req=redox_editor_ui::AssetSpawnRequest::new(root.join("shared.glb"));
            let actor=crate::app::place_asset_preview(&mut world,&req,"GLB",None,Some(&assets));
            world.add_component(actor,redox_math::Transform {translation:Vec3::new(0.0,y,0.5),scale:Vec3::splat(0.35),..Default::default()});
            world.add_component(actor,MaterialHandle::default());
            let name=materials[i].0;
            world.get_component_mut::<AssetRefs>(actor).unwrap().set("MaterialHandle",Some(assets.guid_of(name).unwrap().to_string()),Some(name.into()));
            world.add_component(actor,MaterialParamOverrides::new(vec![MaterialParamOverride {name:"tint".into(),value:color}]));
            redox_ecs::hierarchy::set_parent(&mut world,actor,branch);
            originals.push(GuidResolver::ensure(&mut world,actor));
        }
        (branch,originals)
    };
    let camera=EditorCamera {eye:Vec3::new(0.0,0.0,4.0),pitch:0.0,viewport_size:(96,96),..Default::default()};
    let mut render=|world:&redox_ecs::World,label:&str,count:usize| {
        let mut draws=crate::render_entities::collect_editor_viewport_draws(world);
        crate::render_entities::resolve_project_draws(&mut draws,&assets);
        // Filter non-mesh grouping proxies from the evidence frame only.
        // Leave the actual editor collector and all GLB draw packets intact.
        draws.retain(|draw| draw.mesh_ref.is_some());
        assert_eq!(draws.len(),count);
        if count==4 {
            let expected = [-0.65_f32,0.35].into_iter().flat_map(|x| [-0.65_f32,0.45].into_iter().map(move |y| {
                let parent = Mat4::from_rotation_translation(redox_math::Quat::from_rotation_z(0.25),Vec3::new(x,0.2,0.0));
                parent * Mat4::from_scale_rotation_translation(Vec3::splat(0.35),redox_math::Quat::IDENTITY,Vec3::new(0.0,y,0.5))
            })).collect::<Vec<_>>();
            for matrix in expected {
                assert_eq!(draws.iter().filter(|draw| draw.editor_world.is_some_and(|got| got.abs_diff_eq(matrix,1e-5))).count(),1);
            }
        }
        host.render(&camera,&draws,None,ViewportShading::Unlit,Some(&root),None,Some(world));
        assert!(host.mesh_cache.missing_entities().is_empty());
        assert!(!host.renderer.as_ref().unwrap().vg_use_vis_path);
        let png=root.join("frame.png");
        host.screenshot_to_png(&png).unwrap();
        let image=image::open(png).unwrap().to_rgba8();
        if let Some(dir)=std::env::var_os("REDOX_DUPLICATE_VIEWPORT_FRAMES") {
            let dir=std::path::PathBuf::from(dir).join(if masked {"masked"} else if textured {"opaque-textured"} else {"opaque-flat"});
            std::fs::create_dir_all(&dir).unwrap();
            image.save(dir.join(format!("{label}.png"))).unwrap();
        }
        if count==4 && !textured {
            // White GLB triangles are separated in all four camera quadrants.
            let mut quadrants = [0;4];
            for (x,y,p) in image.enumerate_pixels() {
                if (p[0]>170 && p[1]<20 && p[2]<20) || (p[1]>170 && p[0]<20 && p[2]<20) || (p[2]>170 && p[0]<20 && p[1]<20) {
                    quadrants[usize::from(x>=48)+2*usize::from(y>=48)]+=1;
                }
            }
            eprintln!("four GLB world positions: colored pixels by quadrant={quadrants:?}");
            assert!(quadrants.iter().all(|count| *count>10));
        }
        let mut slots: Vec<_> = host.object_scratch.iter().skip(1).map(|object| object.material_index).collect();
        slots.sort_unstable();
        if masked {
            let renderer=host.renderer.as_ref().unwrap();
            for slot in &slots {
                let mat=renderer.registry.legacy_material(*slot as usize).unwrap();
                assert!(mat.alpha_test && mat.texture_index.is_some());
                assert_eq!(mat.alpha_cutoff,Some(0.6));
            }
        }
        (image,slots)
    };
    let before=render(&core.world.lock(),"Before",2);
    let ctx=egui::Context::default();
    let frame=|events| {
        let mut rect=egui::Rect::ZERO;
        let mut out=ctx.run_ui(egui::RawInput {events,..Default::default()},|ui| {
            rect=redox_editor_ui::outliner::duplicate_outliner_button(ui,&core,branch).rect;
        });
        out.textures_delta.clear();
        rect
    };
    let pos=frame(vec![]).center();
    for pressed in [true,false] { frame(vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton {
        pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE,
    }]); }
    let copied=render(&core.world.lock(),"Duplicate",4);
    eprintln!("Duplicate GLB frame changed={}",before.0!=copied.0);
    assert!(core.undo.lock().undo(&mut core.world.lock(),&core.registry.lock()));
    assert_eq!(render(&core.world.lock(),"Undo",2).0,before.0);
    assert!(core.undo.lock().redo(&mut core.world.lock(),&core.registry.lock()));
    assert_eq!(render(&core.world.lock(),"Redo",4).0,copied.0);
    // Resolve the renewed handles after redo and edit only the copied actor.
    let path=root.join("reopened.scene.ron");
    SceneDocument::new("Duplicate viewport").save_as(&path,&core.registry.lock(),&mut core.world.lock()).unwrap();
    let mut reopened=redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&path,&core.registry.lock(),&mut reopened,&root).unwrap();
    assert_eq!(render(&reopened,"Reopen",4).0,copied.0);
    let candidate = crate::render_entities::collect_editor_viewport_draws(&reopened)
        .into_iter().find(|draw| draw.mesh_ref.is_some()
            && draw.editor_world.is_some_and(|matrix| matrix.w_axis.x>0.4 && matrix.w_axis.y<0.0))
        .unwrap();
    let actor = reopened.all_entities().find(|entity| entity.id()==candidate.entity_id).unwrap();
    let guid = GuidResolver::guid_of(&reopened,actor).unwrap();
    assert!(!original.contains(&guid));
    let old = reopened.get_component::<MaterialParamOverrides>(actor).unwrap().clone();
    let mut edited = old.clone();
    edited.values[0].value=[0.,1.,0.,1.];
    let cmd=UndoCommand::SetComponent {
        guid, type_name:MaterialParamOverrides::type_name().into(),
        before:Some(old.to_value()),after:Some(edited.to_value()),
    };
    cmd.apply(&mut reopened,&core.registry.lock()).unwrap();
    let mut tint_history=redox_editor_core::UndoStack::default();
    tint_history.push(cmd);
    let changed=render(&reopened,"Changed_Tint",4);
    let mut changed_by_quadrant=[0;4];
    for (x,y,pixel) in copied.0.enumerate_pixels() {
        if pixel!=changed.0.get_pixel(x,y) {
            changed_by_quadrant[usize::from(x>=48)+2*usize::from(y>=48)]+=1;
        }
    }
    eprintln!("Duplicate viewport slots {:?} -> {:?}; changed readback pixels per quadrant {changed_by_quadrant:?}",copied.1,changed.1);
    assert_eq!(&changed_by_quadrant[..3], &[0,0,0]);
    assert!(changed_by_quadrant[3]>15);
    assert!(changed.0.pixels().any(|p| p[1]>if textured {100} else {170} && p[0]<20 && p[2]<20));
    if masked {
        // Postprocessed antialiasing can round edge colors into the background
        // differently for red and green; compare saturated interior coverage.
        let coverage = |frame: &image::RgbaImage, channel: usize| frame.enumerate_pixels()
            .filter(|(x,y,p)| *x>=48 && *y>=48 && p[channel]>100
                && p[1-channel]<20 && p[2]<20)
            .map(|(x,y,_)| (x,y)).collect::<Vec<_>>();
        let covered = coverage(&changed.0,1);
        eprintln!("MASK solid interior {}, changed {} vs opaque control 135",
            covered.len(), changed_by_quadrant[3]);
        let previous = coverage(&copied.0,0);
        assert!(covered.iter().filter(|pixel| previous.contains(pixel)).count()>=25);
        assert!(covered.len().abs_diff(previous.len())<=10);
        assert_eq!(copied.0.get_pixel(64,58),changed.0.get_pixel(64,58));
        assert!(covered.len()>10);
        assert!(changed_by_quadrant[3]<135);
    }
    if textured {
        let green_values: std::collections::BTreeSet<_> = changed.0.enumerate_pixels()
            .filter(|(x,y,p)| *x>=48 && *y>=48 && p[1]>65 && p[0]<20 && p[2]<20)
            .map(|(_,_,p)| p[1]).collect();
        assert!(green_values.len()>4, "the tinted surface must still sample its nonuniform albedo");
    }
    assert!(tint_history.undo(&mut reopened,&core.registry.lock()));
    assert_eq!(render(&reopened,"Tint_Undo",4),copied);
    assert!(tint_history.redo(&mut reopened,&core.registry.lock()));
    assert_eq!(render(&reopened,"Tint_Redo",4),changed);
    let tinted=root.join("tinted.scene.ron");
    SceneDocument::new("Tinted").save_as(&tinted,&core.registry.lock(),&mut reopened).unwrap();
    let mut loaded=redox_ecs::World::new();
    redox_editor_ui::file_menu::open_project_level(&tinted,&core.registry.lock(),&mut loaded,&root).unwrap();
    assert_eq!(render(&loaded,"Tint_Reopen",4),changed);
    assert_eq!(std::fs::read(root.join("shared.glb")).unwrap(),glb);
    for (name,bytes) in &materials {assert_eq!(std::fs::read_to_string(root.join(name)).unwrap(),*bytes);}
    assert!(pollster::block_on(scope.pop()).is_none());
    std::fs::remove_dir_all(&root).unwrap();
}
