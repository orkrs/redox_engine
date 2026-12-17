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
            editor_world: None,
            editor_material_graph: None,
            entity_id: entity.id(),
            transform,
            mesh_path,
            mesh_ref,
            material_overrides,
        });
    }
}

/// Editor-only preview; the authored Transform and the runtime/CLI draws stay unchanged.
pub fn collect_editor_viewport_draws(world: &World) -> Vec<ViewportDrawItem> {
    use redox_editor_core::local_yaw_track::{LocalYawPreview, LocalYawTrack};
    use redox_editor_core::scale_track::{ScaleXPreview, ScaleXTrack};
    use redox_editor_core::translation_track::{TranslationAxis, TranslationXPreview, TranslationXTrack};
    let mut draws = collect_viewport_draws(world);
    // Collector and cursor are keyed by the same live entity IDs; history and
    // reopened scenes never restore the transient cursor.
    let sampled: std::collections::HashMap<_, _> =
        world.query::<(redox_ecs::Entity, &TranslationXTrack, &TranslationXPreview)>()
            .iter(world).map(|(e, track, cursor)| {
                let time = cursor.sampled_time(track.duration());
                let pose = TranslationAxis::ALL.map(|axis| track.sample_axis(axis, time));
                (e.id(), (time, pose))
            })
            .collect();
    let scale_samples: std::collections::HashMap<_, _> = world
        .query::<(redox_ecs::Entity, &ScaleXTrack, &ScaleXPreview)>()
        .iter(world)
        .filter_map(|(e, track, cursor)| {
            let translation_time = sampled.get(&e.id()).map(|&(time, _)| time);
            let time = cursor.sampled_time(track.duration(), translation_time);
            track.sample(time).map(|value| (e.id(), value))
        })
        .collect();
    let yaw_samples: std::collections::HashMap<_, _> = world
        .query::<(redox_ecs::Entity, &LocalYawTrack, &LocalYawPreview)>()
        .iter(world)
        .map(|(e, track, cursor)| {
            let translation_time = sampled.get(&e.id()).map(|&(time, _)| time);
            (e.id(), (track, cursor.sampled_time(track.duration(), translation_time)))
        })
        .collect();
    for draw in &mut draws {
        if let Some(&(_, [x, y, z])) = sampled.get(&draw.entity_id) {
            if let Some(x) = x { draw.transform.translation.x = x; }
            if let Some(y) = y { draw.transform.translation.y = y; }
            if let Some(z) = z { draw.transform.translation.z = z; }
        }
        if let Some(&scale_x) = scale_samples.get(&draw.entity_id) {
            draw.transform.scale.x = scale_x;
        }
        if let Some(&(track, time)) = yaw_samples.get(&draw.entity_id) {
            draw.transform.rotation = track.compose(draw.transform.rotation, time);
        }
    }
    let materials: std::collections::HashMap<_,_> = world.query::<(redox_ecs::Entity,&AssetRefs)>()
        .iter(world).filter_map(|(entity,refs)| {
            let reference = refs.get("MaterialHandle")?;
            Some((entity.id(),ViewportSceneAssetRef {
                guid:reference.guid.clone(),path:reference.path.clone(),
                kind:redox_editor_viewport::asset_bridge::ViewportAssetKind::Material,
            }))
        }).collect();
    for draw in &mut draws {
        draw.editor_material_graph = materials.get(&draw.entity_id).cloned();
    }
    compose_editor_world(world,&mut draws);
    draws
}

/// Propagate the sampled editor locals, not a runtime transform cache. Keep
/// full affine matrices so a nonuniform scale and rotation cannot lose shear.
fn compose_editor_world(world: &World,draws: &mut [ViewportDrawItem]) {
    use redox_ecs::{Entity,hierarchy::Parent};
    use redox_math::Mat4;
    use std::collections::{HashMap,HashSet};

    if world.query::<&Parent>().iter(world).next().is_none() {
        return;
    }
    let entities: HashMap<u32,Entity> = world.all_entities().map(|entity| (entity.id(),entity)).collect();
    let locals: HashMap<u32,Mat4> = draws.iter().map(|draw| (draw.entity_id,draw.transform.matrix())).collect();
    let mut resolved = HashMap::<Entity,Option<Mat4>>::new();
    for draw in draws {
        let Some(&entity) = entities.get(&draw.entity_id) else { continue };
        if world.get_component::<Parent>(entity).is_none() { continue; }
        let mut current = entity;
        let mut seen = HashSet::new();
        let mut chain = Vec::new();
        let mut result = loop {
            if let Some(matrix) = resolved.get(&current) { break *matrix; }
            if !world.is_alive(current) || !seen.insert(current) { break None; }
            chain.push(current);
            match world.get_component::<Parent>(current) {
                Some(parent) => current=parent.0,
                None => break Some(Mat4::IDENTITY),
            }
        };
        for node in chain.into_iter().rev() {
            result = result.map(|parent| {
                parent * locals.get(&node.id()).copied().unwrap_or(Mat4::IDENTITY)
            });
            resolved.insert(node,result);
        }
        draw.editor_world = result;
    }
}

/// Apply the active registry to draw copies, never erasing an unresolved saved
/// hint. A registered mesh missing from this project cannot draw a namesake.
pub fn resolve_project_draws(
    draws: &mut [ViewportDrawItem],
    assets: &redox_asset::AssetRegistry,
) {
    for draw in draws {
        if let Some(reference) = draw.editor_material_graph.as_mut() {
            reference.path = reference.guid.as_deref().and_then(|guid| guid.parse().ok())
                .and_then(|guid| assets.path_of(guid)).filter(|path| path.ends_with(".matgraph"))
                .map(str::to_owned);
        }
        if let Some(reference) = draw.mesh_ref.as_mut()
            && let Some(guid) = reference.guid.as_deref()
        {
            draw.mesh_path = None;
            reference.path = guid.parse().ok().and_then(|guid| assets.path_of(guid))
                .map(str::to_owned);
        }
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
