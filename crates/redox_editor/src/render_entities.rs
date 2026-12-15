//! World → [`ViewportDrawItem`] for the engine render host.

use redox_ecs::World;
use redox_editor_ui::EditorMeshProxy;
use redox_editor_viewport::{ViewportDrawItem, ViewportSceneAssetRef};
use redox_math::Transform;
use redox_render::MaterialParamOverrides;
use redox_scene::AssetRefs;

/// Collects every visible entity with a transform for viewport rendering.
pub fn collect_viewport_draws(world: &World) -> Vec<ViewportDrawItem> {
    let mut out = Vec::new();
    collect_viewport_draws_into(world, &mut out);
    out
}

/// [`collect_viewport_draws`] into a caller-owned buffer (reused across
/// frames by the editor redraw path).
///
/// Iterates the typed `(Entity, &Transform)` query instead of scanning every
/// entity and probing for a transform (EDT-01). There is deliberately no
/// Y-coordinate filter (EDT-02): basements and below-origin geometry are
/// legitimate scene content — visibility is the camera's business.
pub fn collect_viewport_draws_into(world: &World, out: &mut Vec<ViewportDrawItem>) {
    out.clear();
    for (entity, transform) in world.query::<(redox_ecs::Entity, &Transform)>().iter(world) {
        let transform = *transform;
        let mesh_path = world
            .get_component::<EditorMeshProxy>(entity)
            .map(|p| p.path.clone());
        let mesh_ref = world
            .get_component::<AssetRefs>(entity)
            .and_then(|refs| refs.get("MeshHandle"))
            .and_then(ViewportSceneAssetRef::from_scene_ref);
        let material_overrides = world
            .get_component::<MaterialParamOverrides>(entity)
            .map(|o| o.values.clone())
            .unwrap_or_default();
        out.push(ViewportDrawItem {
            entity_id: entity.id(),
            transform,
            mesh_path,
            mesh_ref,
            material_overrides,
        });
    }
}

/// Merges scene [`AssetRefs`] when spawning from the asset browser.
pub fn stamp_mesh_ref(world: &mut World, entity: redox_ecs::Entity, path: &std::path::Path) {
    if world.get_component::<AssetRefs>(entity).is_none() {
        world.add_component(entity, AssetRefs::default()); // undo: tx
    }
    let rel = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string);
    if let Some(refs) = world.get_component_mut::<AssetRefs>(entity) {
        refs.set("MeshHandle", None, rel);
    }
}
