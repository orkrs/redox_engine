//! F4-05: incremental render-object extraction reuses unchanged objects.
//!
//! First extract rebuilds every object; a second extract over an unchanged
//! world rebuilds nothing; mutating one `Transform` rebuilds exactly that
//! object; despawning prunes the cache. Skipped without a GPU adapter.

#![allow(clippy::unwrap_used)]

mod common;

use redox_asset::{AssetId, Handle};
use redox_ecs::World;
use redox_math::Vec3;
use redox_render::asset_types::{MaterialData, MeshData};
use redox_render::mesh::primitive::create_cube;
use redox_render::systems::{MaterialHandle, MeshHandle, RenderExtractCache, Transform};

fn translation_x(matrix: &redox_math::Mat4) -> f32 {
    matrix.to_cols_array()[12]
}

#[test]
fn extract_cache_reuses_unchanged_objects() {
    let _gpu = common::lock_gpu();
    let Some(adapter) = common::adapter() else {
        return;
    };
    let Some(mut renderer) = common::renderer(&adapter, 64) else {
        return;
    };

    let mesh_handle = Handle::new(AssetId(9_101));
    let material_handle = Handle::new(AssetId(9_102));
    renderer
        .add_mesh_from_asset(mesh_handle, &create_cube())
        .expect("mesh upload");
    renderer
        .add_material_from_asset(material_handle, &MaterialData::solid(Vec3::ONE))
        .expect("material upload");

    let mut world = World::new();
    let mut entities = Vec::new();
    for i in 0..3 {
        let e = world.spawn_bundle((
            Transform::from_translation(Vec3::new(i as f32 * 2.0, 0.0, 0.0)),
            MeshHandle(mesh_handle),
            MaterialHandle(material_handle),
        ));
        entities.push(e);
    }

    let mut cache = RenderExtractCache::new();
    let mut out = Vec::new();

    cache.extract(&world, &mut renderer, &mut out);
    assert_eq!(out.len(), 3);
    assert_eq!(cache.rebuilds(), 3);
    assert_eq!(cache.reuses(), 0);
    assert_eq!(cache.cached(), 3);

    // Unchanged world: everything is a reuse, nothing rebuilt.
    cache.extract(&world, &mut renderer, &mut out);
    assert_eq!(out.len(), 3);
    assert_eq!(cache.rebuilds(), 3, "no rebuilds expected");
    assert_eq!(cache.reuses(), 3);

    // Mutating one Transform rebuilds exactly that object.
    world.begin_frame();
    world
        .get_component_mut::<Transform>(entities[1])
        .expect("has Transform")
        .translation
        .x = 42.0;
    let before: Vec<f32> = out.iter().map(|o| translation_x(&o.model_matrix)).collect();
    cache.extract(&world, &mut renderer, &mut out);
    assert_eq!(cache.rebuilds(), 4, "only the mutated object rebuilds");
    assert_eq!(cache.reuses(), 5);
    let after: Vec<f32> = out.iter().map(|o| translation_x(&o.model_matrix)).collect();
    assert_eq!(after.len(), before.len());
    assert!(
        after.contains(&42.0),
        "mutated translation visible: {after:?}"
    );
    assert!(before.contains(&2.0), "old translation was in first frame");

    // Despawn prunes the cache entry.
    world.despawn(entities[0]);
    cache.extract(&world, &mut renderer, &mut out);
    assert_eq!(out.len(), 2);
    assert_eq!(cache.cached(), 2);
    assert_eq!(cache.rebuilds(), 4, "despawn must not rebuild survivors");
}

#[test]
fn extract_cache_reacts_to_component_removal() {
    let _gpu = common::lock_gpu();
    let Some(adapter) = common::adapter() else {
        return;
    };
    let Some(mut renderer) = common::renderer(&adapter, 64) else {
        return;
    };
    let mesh_handle = Handle::<MeshData>::new(AssetId(9_201));
    let material_handle = Handle::new(AssetId(9_202));
    renderer
        .add_mesh_from_asset(mesh_handle, &create_cube())
        .expect("mesh upload");
    renderer
        .add_material_from_asset(material_handle, &MaterialData::solid(Vec3::ONE))
        .expect("material upload");

    let mut world = World::new();
    let e = world.spawn_bundle((
        Transform::from_translation(Vec3::ZERO),
        MeshHandle(mesh_handle),
        MaterialHandle(material_handle),
    ));

    let mut cache = RenderExtractCache::new();
    let mut out = Vec::new();
    cache.extract(&world, &mut renderer, &mut out);
    assert_eq!(out.len(), 1);

    // Removing MaterialHandle makes the entity unresolvable for extraction.
    assert!(world.remove_component::<MaterialHandle>(e));
    cache.extract(&world, &mut renderer, &mut out);
    assert_eq!(out.len(), 0);
    assert_eq!(cache.cached(), 0, "unresolvable entry pruned");
}
