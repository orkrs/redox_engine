//! Editor-side lifetime and material binding for the shared cluster DAG renderer.

use std::collections::{HashMap, HashSet};

use redox_editor_viewport::ResolvedViewportMesh;
use redox_math::Mat4;
use redox_render::Renderer;
use redox_render::virtual_geometry::{VGAssetId, VGInstanceHandle, cache};

/// Only enable the replacement route with GPU-counted indirect draws. On the
/// readback fallback, the previous camera's zero count can hide newly visible
/// objects; the editor keeps the normal mesh on those devices.
const FEATURES: wgpu::Features = wgpu::Features::INDIRECT_FIRST_INSTANCE
    .union(wgpu::Features::PRIMITIVE_INDEX)
    .union(wgpu::Features::MULTI_DRAW_INDIRECT_COUNT);

pub(super) fn supported(device: &wgpu::Device) -> bool {
    can_replace_with_dag(device.features(), &device.limits())
}

fn can_replace_with_dag(features: wgpu::Features, limits: &wgpu::Limits) -> bool {
    features.contains(FEATURES)
        && limits.max_sampled_textures_per_shader_stage >= 18
        && limits.max_storage_buffers_per_shader_stage >= 10
}

#[cfg(test)]
#[test]
fn editor_dag_replacement_requires_counted_draws_and_granted_limits() {
    let limits = wgpu::Limits {
        max_sampled_textures_per_shader_stage: 18,
        max_storage_buffers_per_shader_stage: 10,
        ..Default::default()
    };
    assert!(can_replace_with_dag(FEATURES, &limits));
    assert!(!can_replace_with_dag(
        FEATURES - wgpu::Features::MULTI_DRAW_INDIRECT_COUNT,
        &limits
    ));
    assert!(!can_replace_with_dag(
        FEATURES,
        &wgpu::Limits {
            max_storage_buffers_per_shader_stage: 9,
            ..limits
        }
    ));
}

#[derive(Default)]
pub(super) struct EditorVg {
    enabled: bool,
    assets: HashMap<(u64, u32), VGAssetId>,
    unavailable: HashSet<(u64, u32)>,
    instances: HashMap<u32, ((u64, u32), VGInstanceHandle)>,
    replacements: Vec<u32>,
}

impl EditorVg {
    pub(super) fn refresh_bakes(&mut self) {
        self.unavailable.clear();
    }

    pub(super) fn begin(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.replacements.clear();
    }

    pub(super) fn observe(
        &mut self,
        renderer: &mut Renderer,
        mesh: &ResolvedViewportMesh,
        entity: u32,
        material: usize,
        transform: Mat4,
    ) {
        if !self.enabled {
            return;
        }
        let (Some(key), Ok(material), Some(vg)) = (
            mesh.vg_dag_key,
            u32::try_from(material),
            renderer.vg_system.as_mut(),
        ) else {
            return;
        };
        let key = (key, material);
        if self.unavailable.contains(&key) {
            return;
        }
        let asset = if let Some(&asset) = self.assets.get(&key) {
            asset
        } else {
            let Some(mut dag) = cache::load_cached_dag(key.0) else {
                self.unavailable.insert(key);
                return;
            };
            // The on-disk DAG is geometry, not an ephemeral GPU slot.
            dag.material_index = material;
            let Some(asset) = vg.register_dag_asset(dag, &renderer.queue) else {
                self.unavailable.insert(key);
                return;
            };
            self.assets.insert(key, asset);
            asset
        };
        let transform = transform.to_cols_array_2d();
        if let Some(&(previous, handle)) = self.instances.get(&entity) {
            if previous == key {
                vg.update_instance_transform(handle, transform);
                self.replacements.push(entity);
                return;
            }
            vg.despawn_instance(handle);
            self.instances.remove(&entity);
        }
        if let Some(handle) = vg.spawn_dag_instance(asset, transform) {
            self.instances.insert(entity, (key, handle));
            self.replacements.push(entity);
        }
    }

    pub(super) fn end(&mut self, renderer: &mut Renderer) -> &[u32] {
        self.replacements.sort_unstable();
        self.replacements.dedup();
        if let Some(vg) = renderer.vg_system.as_mut() {
            self.instances.retain(|entity, (_, handle)| {
                let active = self.replacements.binary_search(entity).is_ok();
                if !active {
                    vg.despawn_instance(*handle);
                }
                active
            });
        }
        &self.replacements
    }
}
