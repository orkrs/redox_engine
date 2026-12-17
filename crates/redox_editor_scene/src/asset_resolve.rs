//! Binds runtime render handles from stored scene references after assets are imported.

use redox_asset::Handle;
use redox_ecs::World;
use redox_render::asset_types::{MaterialData, MeshData};
use redox_render::{MaterialHandle, MeshHandle};
use redox_scene::{AssetKind, AssetRefs};

/// Sets [`MeshHandle`] and [`MaterialHandle`] slots from [`AssetRefs`] GUIDs.
///
/// Unresolved GUIDs leave the default handle; the stored reference is untouched.
/// Returns how many handles were bound.
pub fn bind_render_handles(
    world: &mut World,
    mesh: impl Fn(&str) -> Option<Handle<MeshData>>,
    material: impl Fn(&str) -> Option<Handle<MaterialData>>,
) -> usize {
    let entities: Vec<_> = world.all_entities().collect();
    let mut bound = 0;
    for entity in entities {
        let pending: Vec<(AssetKind, String)> = {
            let Some(refs) = world.get_component::<AssetRefs>(entity) else {
                continue;
            };
            refs.0
                .iter()
                .filter_map(|item| {
                    let guid = item.guid.clone()?;
                    let kind = if item.kind != AssetKind::Unknown {
                        item.kind
                    } else {
                        AssetKind::from_component(&item.component)
                    };
                    Some((kind, guid))
                })
                .collect()
        };
        for (kind, guid) in pending {
            match kind {
                AssetKind::Mesh => {
                    if let Some(handle) = mesh(&guid) {
                        if let Some(existing) = world.get_component_mut::<MeshHandle>(entity) {
                            *existing = MeshHandle(handle);
                        } else {
                            world.add_component(entity, MeshHandle(handle)); // undo: n/a
                        }
                        bound += 1;
                    }
                }
                AssetKind::Material => {
                    if let Some(handle) = material(&guid) {
                        if let Some(existing) = world.get_component_mut::<MaterialHandle>(entity) {
                            *existing = MaterialHandle(handle);
                        } else {
                            world.add_component(entity, MaterialHandle(handle)); // undo: n/a
                        }
                        bound += 1;
                    }
                }
                AssetKind::Unknown => {}
            }
        }
    }
    bound
}

/// Resolve a scene reference with GUID authority. A stale path hint cannot
/// select another asset if the original GUID has gone missing.
pub fn resolve_project_asset(
    assets: &redox_asset::AssetRegistry,
    guid: Option<&str>,
    path: Option<&str>,
) -> crate::ResolvedAssetRef {
    use crate::ResolvedAssetRef;
    if let Some(guid) = guid {
        if let Some(current) = guid.parse().ok().and_then(|id| assets.path_of(id)) {
            return ResolvedAssetRef::Found {
                guid: guid.to_owned(), path: current.to_owned(),
            };
        }
    } else if let Some(path) = path {
        if let Some(guid) = assets.guid_of(path) {
            return ResolvedAssetRef::Restored {
                guid: guid.to_string(), path: path.to_owned(),
            };
        }
    } else {
        return ResolvedAssetRef::Unset;
    }
    ResolvedAssetRef::Missing {
        guid: guid.map(str::to_owned), path: path.map(str::to_owned),
    }
}
