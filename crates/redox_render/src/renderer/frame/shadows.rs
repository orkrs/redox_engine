//! Shadow preparation: VSM dirty-page selection and the point-light atlas jobs.

use super::super::*;

impl Renderer {
    /// Updates the directional VSM clipmap for this frame and returns the pages that
    /// need (re-)rendering. Empty when VSM is disabled.
    pub(super) fn collect_vsm_dirty_pages(
        &mut self,
        objects: &[RenderObject],
        cam_eye: Vec3,
        light_dir: Vec3,
    ) -> Vec<crate::shadow::vsm_clipmap::DirtyPage> {
        // A probe capture renders from the probe centre: its faces must not move the clipmap.
        if self.vsm_enabled && !self.probe_capture_active {
            self.vsm_clipmap.update(cam_eye, light_dir);
            let mut aabbs: Vec<redox_math::Aabb> = objects.iter().map(|o| o.bounds).collect();
            // Always request pages near the camera frustum, not only object bounds.
            let frustum_pad = self.camera_far * 0.15;
            aabbs.push(redox_math::Aabb {
                min: cam_eye - redox_math::Vec3::splat(frustum_pad),
                max: cam_eye + redox_math::Vec3::splat(frustum_pad),
            });
            // Only dynamic casters are tracked; each is matched by its id, so list order does
            // not matter. Only the objects that actually moved (or appeared/vanished) refresh
            // their pages, both where they were and where they are now.
            let dynamic: Vec<&RenderObject> = objects
                .iter()
                .filter(|o| crate::shadow::is_dynamic_caster(o.shadow_class, &o.bounds, o.deforms))
                .collect();
            let dynamic_poses: Vec<(u32, redox_math::Mat4, redox_math::Aabb)> = dynamic
                .iter()
                .map(|o| (o.id, o.model_matrix, o.bounds))
                .collect();
            let mut moved_aabbs = crate::shadow::moved_shadow_bounds(
                &self.prev_dynamic_poses,
                &dynamic_poses,
                crate::shadow::SHADOW_MOVED_EPS,
            );
            self.prev_dynamic_poses = crate::shadow::next_shadow_poses(
                &self.prev_dynamic_poses,
                &dynamic_poses,
                crate::shadow::SHADOW_MOVED_EPS,
            );
            // Deforming casters (skinning, morphs, WPO) can change shape without moving: their
            // pages refresh whenever the pose version changes, against last frame's bounds.
            let deforming: Vec<(u32, u32, redox_math::Aabb)> = dynamic
                .iter()
                .filter(|o| o.deforms)
                .map(|o| (o.id, o.pose_version, o.bounds))
                .collect();
            moved_aabbs.extend(crate::shadow::deformed_shadow_bounds(
                &self.prev_deform_poses,
                &deforming,
            ));
            self.prev_deform_poses = deforming
                .iter()
                .map(|&(id, version, bounds)| (id, (version, bounds)))
                .collect();
            self.vsm_clipmap.invalidate_aabbs(&moved_aabbs);
            // Fine pages come from the screen feedback (what the pixels actually see); the
            // two coarsest levels are requested for the scene bounds as a safety net while
            // that feedback is a frame or two behind.
            let mut requested = self.vsm_clipmap.coarse_fallback_bits(&aabbs, 2);
            for (word, fed) in requested
                .iter_mut()
                .zip(self.vsm_page_request.latest_bits())
            {
                *word |= *fed;
            }
            let dirty = self.vsm_clipmap.requested_dirty_pages(&requested);
            self.vsm_dirty_pages_last_frame = dirty.len() as u32;
            self.vsm_warm = dirty.is_empty();
            dirty
        } else {
            Vec::new()
        }
    }

    /// Point-light cube shadows: multi-caster tiled atlas.
    ///
    /// The atlas is 8192² of 512² tiles (16×16 grid = 256 tiles = 42 casters). Casters
    /// are prioritised nearest-to-camera; overflow lights render unshadowed (`NO_TILE`
    /// in the GPU light struct). Also patches the clustered-lights buffer with each
    /// caster's face matrices and tile base.
    pub(super) fn prepare_point_atlas_jobs(
        &mut self,
        objects: &[RenderObject],
        cam_eye: Vec3,
        atlas_jobs: &mut Vec<AtlasCasterJob>,
    ) {
        use crate::shadow::atlas_allocator::{NO_TILE, ShadowAtlasAllocator};

        // Sort casters by distance to the camera (closest first), reusing
        // the scratch buffers so steady-state frames allocate nothing here
        // (F12-06). Previous jobs' face-vec storage returns to the pool.
        let mut face_pool = std::mem::take(&mut self.face_vis_pool);
        for job in atlas_jobs.drain(..) {
            face_pool.extend(job.face_vis);
        }
        self.caster_order_scratch.clear();
        self.caster_order_scratch.extend(
            self.current_point_lights
                .iter()
                .enumerate()
                .filter(|(_, l)| l.cast_shadows)
                .map(|(i, l)| (i, (l.position - cam_eye).length_squared())),
        );
        self.caster_order_scratch
            .sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

        let mut allocator = ShadowAtlasAllocator::new();
        allocator.begin_frame();
        self.tile_bases_scratch.clear();

        let mut local_shadow_matrices = [Mat4::IDENTITY; 6];
        let face_forward_up: [(Vec3, Vec3); 6] = [
            (Vec3::X, Vec3::Y),     // PosX
            (Vec3::NEG_X, Vec3::Y), // NegX
            (Vec3::Y, Vec3::NEG_Z), // PosY
            (Vec3::NEG_Y, Vec3::Z), // NegY
            (Vec3::Z, Vec3::Y),     // PosZ
            (Vec3::NEG_Z, Vec3::Y), // NegZ
        ];

        for (caster_ord, &(light_idx, _)) in self.caster_order_scratch.iter().enumerate() {
            let tile_base = allocator.allocate(light_idx as u64);
            if tile_base == NO_TILE {
                continue;
            }
            if caster_ord >= crate::shadow::atlas_allocator::MAX_CASTERS as usize {
                break;
            }
            self.tile_bases_scratch.push((light_idx, tile_base));

            let light = &self.current_point_lights[light_idx];
            let light_pos = light.position;
            let near = 0.05_f32;
            let far = light.radius.max(0.5);
            let proj = redox_math::perspective(std::f32::consts::FRAC_PI_2, 1.0, near, far);
            for (fi, (fwd, up)) in face_forward_up.iter().enumerate() {
                let target = light_pos + *fwd;
                let view = redox_math::look_at(light_pos, target, *up);
                local_shadow_matrices[fi] = proj * view;
            }

            let face_base = caster_ord * 6;
            for (face_i, m) in local_shadow_matrices.iter().enumerate() {
                self.queue.write_buffer(
                    &self.face_matrix_buffers[face_base + face_i],
                    0,
                    bytemuck::bytes_of(&m.to_cols_array_2d()),
                );
            }

            // Per-face visibility from pooled vecs (recycled across frames).
            let mut face_vis: [Vec<bool>; 6] =
                std::array::from_fn(|_| face_pool.pop().unwrap_or_default());
            for (face_i, fv) in face_vis.iter_mut().enumerate() {
                let frustum =
                    redox_math::Frustum::from_view_projection(local_shadow_matrices[face_i]);
                fv.clear();
                fv.extend(objects.iter().map(|o| frustum.intersects_aabb(&o.bounds)));
            }
            atlas_jobs.push(AtlasCasterJob {
                face_base,
                tile_base,
                face_vis,
            });
        }
        // Patch every caster's GPU entry with its face matrices + tile base,
        // then refresh the clustered lights storage buffer.
        if !self.tile_bases_scratch.is_empty() {
            use crate::light::PointLightGpu;
            self.gpu_lights_scratch.clear();
            self.gpu_lights_scratch.extend(
                self.current_point_lights
                    .iter()
                    .map(PointLightGpu::from_point_light),
            );

            for &(light_idx, tile_base) in &self.tile_bases_scratch {
                // Recompute this light's matrices (local_shadow_matrices holds
                // only the LAST caster's values at this point).
                let light = &self.current_point_lights[light_idx];
                let near = 0.05_f32;
                let far = light.radius.max(0.5);
                let proj = redox_math::perspective(std::f32::consts::FRAC_PI_2, 1.0, near, far);
                for (fi, (fwd, up)) in face_forward_up.iter().enumerate() {
                    let view = redox_math::look_at(light.position, light.position + *fwd, *up);
                    self.gpu_lights_scratch[light_idx].shadow_matrices[fi] =
                        (proj * view).to_cols_array_2d();
                }
                self.gpu_lights_scratch[light_idx].shadow_tile_base = tile_base;
            }

            let lights_bytes = bytemuck::cast_slice::<PointLightGpu, u8>(&self.gpu_lights_scratch);
            self.queue
                .write_buffer(&self.cluster_manager.point_lights_buffer, 0, lights_bytes);
        }

        self.face_vis_pool = face_pool;
    }
}
