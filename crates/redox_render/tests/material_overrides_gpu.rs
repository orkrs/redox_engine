//! F5-03: per-entity material parameter overrides.
//!
//! Two entities share one mesh/material handle; only their
//! `MaterialParamOverrides` differ. Extraction must resolve them to
//! different managed slots (and the plain entity to the shared base slot),
//! and the rendered centers must show the overridden tints. Skipped without
//! a GPU adapter; `REDOX_REQUIRE_GPU=1` turns a missing adapter into a
//! failure (same convention as the editor GPU tests).

#![allow(clippy::unwrap_used)]

mod common;

use redox_asset::{AssetId, Handle};
use redox_ecs::World;
use redox_matgraph::{MaterialGraph, Node, NodeKind, PortRef, Ty};
use redox_math::{Quat, Vec3};
use redox_render::asset_types::{MaterialData, MeshData};
use redox_render::camera::Camera;
use redox_render::material::{Material, MaterialGraphId, MaterialInstance};
use redox_render::mesh::primitive::create_cube;
use redox_render::resource::ibl::read_texture_ktx2;
use redox_render::systems::{
    MaterialHandle, MaterialParamOverride, MaterialParamOverrides, MeshHandle, RenderExtractCache,
    Transform,
};

const SIZE: u32 = 128;
const GRAPH_ID: u32 = 77;

fn tint_graph() -> MaterialGraph {
    MaterialGraph {
        version: 1,
        name: "override_test".into(),
        nodes: vec![
            Node {
                id: 1,
                kind: NodeKind::Param {
                    name: "tint".into(),
                    ty: Ty::Vec3,
                    default: [0.5, 0.5, 0.5, 0.0],
                },
                inputs: vec![],
            },
            Node {
                id: 2,
                kind: NodeKind::SurfaceOutput,
                inputs: vec![
                    Some(PortRef { node: 1, port: 0 }),
                    None,
                    None,
                    None,
                    None,
                    None,
                ],
            },
        ],
    }
}

fn overrides(tint: [f32; 4]) -> MaterialParamOverrides {
    MaterialParamOverrides::new(vec![MaterialParamOverride {
        name: "tint".into(),
        value: tint,
    }])
}

fn mean_at(pixels: &[u8], cx: u32, cy: u32, half: u32) -> [f32; 3] {
    let mut sum = [0f32; 3];
    let mut n = 0u32;
    for y in cy.saturating_sub(half)..=(cy + half).min(SIZE - 1) {
        for x in cx.saturating_sub(half)..=(cx + half).min(SIZE - 1) {
            let i = ((y * SIZE + x) * 4) as usize;
            sum[0] += pixels[i] as f32;
            sum[1] += pixels[i + 1] as f32;
            sum[2] += pixels[i + 2] as f32;
            n += 1;
        }
    }
    let inv = 1.0 / n as f32;
    [sum[0] * inv, sum[1] * inv, sum[2] * inv]
}

#[test]
fn two_entities_one_material_different_overrides_render_differently() {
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
    let camera = Camera::new(0.9, 1.0, 0.1, 100.0);
    renderer
        .camera_uniform
        .update(&camera, Vec3::new(0.0, 0.0, 9.0), Quat::IDENTITY);
    renderer.update_camera_buffer();

    let mesh_handle = Handle::<MeshData>::new(AssetId(9_301));
    let material_handle = Handle::new(AssetId(9_302));
    renderer
        .add_mesh_from_asset(mesh_handle, &create_cube())
        .expect("mesh upload");
    let base_slot = renderer
        .add_material_from_asset(material_handle, &MaterialData::solid(Vec3::ONE))
        .expect("material upload");

    // Bind the tint graph as a managed instance on the base slot.
    renderer.register_material_graph(MaterialGraphId(GRAPH_ID), tint_graph());
    renderer.set_material_instance_slot(
        base_slot,
        MaterialInstance::with_graph(Material::solid(Vec3::ONE), MaterialGraphId(GRAPH_ID)),
        vec![[0.5, 0.5, 0.5, 0.0]],
    );

    let mut world = World::new();
    let spawn = |world: &mut World, x: f32, tint: Option<[f32; 4]>| {
        let e = world.spawn();
        world.add_component(e, Transform::from_translation(Vec3::new(x, 0.0, 0.0)));
        world.add_component(e, MeshHandle(mesh_handle));
        world.add_component(e, MaterialHandle(material_handle));
        if let Some(tint) = tint {
            world.add_component(e, overrides(tint));
        }
        e
    };
    let red = spawn(&mut world, -2.2, Some([1.0, 0.0, 0.0, 0.0]));
    let plain = spawn(&mut world, 0.0, None);
    let green = spawn(&mut world, 2.2, Some([0.0, 1.0, 0.0, 0.0]));

    let mut cache = RenderExtractCache::new();
    let mut objects = Vec::new();
    cache.extract(&world, &mut renderer, &mut objects);
    assert_eq!(objects.len(), 3);
    fn slot_of(objects: &[redox_render::systems::RenderObject], id: u32) -> usize {
        objects
            .iter()
            .find(|o| o.id == id)
            .expect("object extracted")
            .material_index
    }
    let (red_slot, plain_slot, green_slot) = (
        slot_of(&objects, red.id()),
        slot_of(&objects, plain.id()),
        slot_of(&objects, green.id()),
    );
    assert_eq!(plain_slot, base_slot, "no overrides -> shared base slot");
    assert_ne!(red_slot, base_slot, "override mints its own slot");
    assert_ne!(green_slot, base_slot);
    assert_ne!(
        red_slot, green_slot,
        "different overrides -> different slots"
    );

    // Identical override sets share the cached slot; extraction is stable.
    cache.extract(&world, &mut renderer, &mut objects);
    assert_eq!(cache.rebuilds(), 3);
    assert_eq!(slot_of(&objects, red.id()), red_slot);

    // Render offscreen and sample the three cube centers.
    let texture = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("override_test"),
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
    let view = texture.create_view(&Default::default());
    renderer
        .render_frame_into(&objects, &view)
        .expect("frame renders");
    let pixels = read_texture_ktx2(&renderer.device, &renderer.queue, &texture, false)
        .unwrap()
        .levels
        .swap_remove(0);

    let red_px = mean_at(&pixels, 32, SIZE / 2, 5);
    let plain_px = mean_at(&pixels, SIZE / 2, SIZE / 2, 5);
    let green_px = mean_at(&pixels, SIZE - 33, SIZE / 2, 5);
    assert!(
        red_px[0] > red_px[1] + 25.0,
        "red tint should dominate, got {red_px:?}"
    );
    assert!(
        green_px[1] > green_px[0] + 25.0,
        "green tint should dominate, got {green_px:?}"
    );
    assert!(
        (plain_px[0] - plain_px[1]).abs() < 25.0,
        "plain entity stays neutral grey, got {plain_px:?}"
    );

    // Mutating one override rebuilds only that object with a fresh slot.
    world.begin_frame();
    world
        .get_component_mut::<MaterialParamOverrides>(red)
        .expect("overrides present")
        .set("tint", [0.0, 0.0, 1.0, 0.0]);
    cache.extract(&world, &mut renderer, &mut objects);
    assert_eq!(cache.rebuilds(), 4, "only the mutated entity rebuilds");
    let new_red_slot = slot_of(&objects, red.id());
    assert_ne!(new_red_slot, red_slot, "blue override is a new slot");
    assert_eq!(slot_of(&objects, green.id()), green_slot);
}
