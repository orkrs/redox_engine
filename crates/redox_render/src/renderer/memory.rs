//! GPU memory accounting built from the live resources.

use super::*;
use crate::memory_budget::{MemoryBudget, MemoryCategory, texture_bytes_blocks};

/// Bytes a wgpu texture occupies (all mips, layers, samples; block compressed formats by block).
fn gpu_texture_bytes(texture: &wgpu::Texture) -> u64 {
    let format = texture.format();
    let (block_width, block_height) = format.block_dimensions();
    let block_bytes = format.block_copy_size(None).unwrap_or(0);
    texture_bytes_blocks(
        (
            texture.width(),
            texture.height(),
            texture.depth_or_array_layers(),
        ),
        texture.mip_level_count(),
        (block_width, block_height, block_bytes),
        texture.sample_count(),
        texture.dimension() == wgpu::TextureDimension::D3,
    )
}

impl Renderer {
    /// Sets or clears the byte limit of a memory category. New uploads are rejected when a category
    /// would exceed its limit (see [`Self::try_upload_mesh`] and [`Self::try_upload_texture`]).
    pub fn set_memory_limit(&mut self, category: MemoryCategory, bytes: Option<u64>) {
        self.memory_limits.set_limit(category, bytes);
        if category == MemoryCategory::Textures {
            // Enforcement for the lazily created GI card atlas (spec F2-11): pick the
            // largest atlas size fitting the (possibly new) limit, counting current
            // Textures usage minus the atlas being replaced. A size change drops the
            // existing atlas (freed immediately); it recreates on next GI update.
            let usage = self.memory_usage_inner();
            let current_cards = self.gi.cards.as_ref().map_or(0, |c| c.memory_bytes());
            let base = usage
                .used(MemoryCategory::Textures)
                .saturating_sub(current_cards);
            let size = card_atlas_size_for_budget(base, usage.limit(MemoryCategory::Textures));
            self.gi.set_card_atlas_size(size);
        }
    }

    /// Returns a configured category limit without walking allocated GPU resources.
    pub fn memory_limit(&self, category: MemoryCategory) -> Option<u64> {
        self.memory_limits.limit(category)
    }

    /// Returns whether `bytes` would fit in `category` (ignoring the pending upload).
    pub(crate) fn memory_would_fit(&self, category: MemoryCategory, bytes: u64) -> bool {
        let usage = self.memory_usage_inner();
        match usage.limit(category) {
            None => true,
            Some(limit) => usage
                .used(category)
                .checked_add(bytes)
                .is_some_and(|total| total <= limit),
        }
    }

    pub(crate) fn log_memory_reject(&self, category: MemoryCategory, detail: &str) {
        let mut warned = self.memory_reject_warned.lock();
        if warned.insert(category) {
            log::warn!(
                "memory budget rejected {detail} in category `{}`",
                category.name()
            );
        }
    }

    /// GPU memory by category, computed from the resources that exist right now (so unloading is
    /// always reflected), with the configured limits attached.
    ///
    /// Textures and meshes come from the registry, shadows from the local atlas and the VSM
    /// textures, virtual geometry from its big buffers, `Other` from the render targets, and
    /// `Buffers` from the renderer's persistent uniform and storage buffers.
    pub fn memory_usage(&self) -> MemoryBudget {
        self.memory_reject_warned.lock().clear();
        self.memory_usage_inner()
    }

    fn memory_usage_inner(&self) -> MemoryBudget {
        let mut budget = self.memory_limits.clone();
        budget.add(MemoryCategory::Meshes, self.registry.mesh_bytes());
        // Reflection probe array (RFL-01), allocated once; counted as texture memory.
        budget.add(MemoryCategory::Textures, self.reflection_probes.gpu_bytes());
        for texture in self.registry.textures() {
            budget.add(MemoryCategory::Textures, gpu_texture_bytes(texture));
        }
        if let Some(cards) = self.gi.cards.as_ref() {
            budget.add(MemoryCategory::Textures, cards.memory_bytes());
        }
        let shadows = [
            &self.local_shadow_atlas,
            &self.vsm_pages_tex,
            &self.vsm_shadow_raw_texture,
            &self.vsm_shadow_filtered_texture,
            &self.vsm_shadow_history_texture,
        ];
        for texture in shadows {
            budget.add(MemoryCategory::Shadows, gpu_texture_bytes(texture));
        }
        if let Some(vg) = &self.vg_system {
            budget.add(MemoryCategory::VirtualGeometry, vg.gpu_bytes());
        }
        budget.add(MemoryCategory::Transient, self.transient_pool.gpu_bytes());
        let targets = [
            &self.hdr_msaa_texture,
            &self.material_surface_texture,
            &self.ssao_raw_texture,
            &self.ssao_half_blurred_texture,
            &self.depth_msaa_texture,
            &self.prev_depth_texture,
            &self.ldr_texture,
            &self.smaa_out_texture,
            &self.bloom_scratch_texture,
            &self.taa_velocity_tex,
        ];
        for texture in targets {
            budget.add(MemoryCategory::Other, gpu_texture_bytes(texture));
        }
        // Not counted here: buffers owned by subsystems: cluster_manager (point lights, metadata, light indices, bounds, info),
        // registry material uniforms, skinning_gpu skin buffer, the taa and velocity uniforms, and
        // the per-pass buffers under pass/, post/, gi/, sdf/, shadow/ and virtual_geometry/.
        let buffers = [
            &self.camera_buffer,
            &self.light_buffer,
            &self.shader_debug_buffer,
            &self.tonemap_uniform_buffer,
            &self.model_buffer,
            &self.tonemap_rcas_uniform_buffer,
            &self.prev_model_buffer,
            &self.vsm_pageinfo_buffer,
            &self.vsm_info_buffer,
            &self.vg_material_buffer,
        ];
        for buffer in buffers.into_iter().chain(&self.face_matrix_buffers) {
            budget.add(MemoryCategory::Buffers, buffer.size());
        }
        budget.add(MemoryCategory::Buffers, self.forward_cull.gpu_bytes());
        budget
    }

    /// Text report of [`Self::memory_usage`] for a debug overlay (see [`MemoryBudget::report`]).
    pub fn memory_report(&self) -> String {
        self.memory_usage().report()
    }
}

/// Largest GI card atlas size (texels per side) whose bytes fit `limit` on top of
/// `base_used` already spent in the Textures category (spec F2-11). Falls back to 1.
fn card_atlas_size_for_budget(base_used: u64, limit: Option<u64>) -> u32 {
    [crate::gi::card_atlas::CARD_ATLAS_SIZE, 1024, 512, 256, 1]
        .into_iter()
        .find(|&s| {
            let atlas_bytes = u64::from(s) * u64::from(s) * crate::gi::card_atlas::CARD_TEXEL_BYTES;
            limit.is_none_or(|limit| {
                base_used
                    .checked_add(atlas_bytes)
                    .is_some_and(|total| total <= limit)
            })
        })
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::card_atlas_size_for_budget;
    use crate::gi::card_atlas::{CARD_ATLAS_SIZE, CARD_TEXEL_BYTES};

    fn atlas_bytes(size: u32) -> u64 {
        u64::from(size) * u64::from(size) * CARD_TEXEL_BYTES
    }

    #[test]
    fn no_limit_keeps_full_size() {
        assert_eq!(
            card_atlas_size_for_budget(10_000_000, None),
            CARD_ATLAS_SIZE
        );
    }

    #[test]
    fn tight_limit_shrinks_atlas() {
        assert_eq!(card_atlas_size_for_budget(0, Some(atlas_bytes(1024))), 1024);
        assert_eq!(
            card_atlas_size_for_budget(
                atlas_bytes(1024),
                Some(atlas_bytes(1024) + atlas_bytes(256))
            ),
            256
        );
    }

    #[test]
    fn tiny_limit_falls_back_to_one() {
        assert_eq!(card_atlas_size_for_budget(100, Some(50)), 1);
    }
}
