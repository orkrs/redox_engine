//! Per-frame CPU->GPU sync: camera, lights, models, clusters, virtual geometry.

use super::*;

/// Copy of `v` with its w component replaced by `w`.
fn with_w(v: [f32; 4], w: f32) -> [f32; 4] {
    [v[0], v[1], v[2], w]
}

impl Renderer {
    /// Writes the current camera uniform to the GPU.
    pub fn update_camera_buffer(&mut self) {
        self.staging_ring.write_immediate(
            &self.queue,
            &self.camera_buffer,
            0,
            bytemuck::bytes_of(&self.camera_uniform),
            false,
        );
    }

    /// Returns the current light uniform.
    pub fn pbr_pass_light_uniform(&self) -> LightUniform {
        self.light_uniform
    }

    /// Writes a new light uniform to the GPU.
    ///
    /// When [`Self::vsm_enabled`] is true, forces `soft_shadows = 2` (VSM path)
    /// so the PBR shader never falls through to a classic shadow map.
    pub fn update_light_buffer(&mut self, light: &LightUniform) {
        let mut light = *light;
        if self.vsm_enabled {
            light.soft_shadows = 2;
        }
        self.light_uniform = light;
        self.staging_ring.write_immediate(
            &self.queue,
            &self.light_buffer,
            0,
            bytemuck::bytes_of(&light),
            false,
        );
    }

    /// Writes the shader debug uniform (debug_viz_mode) to the GPU.
    pub fn update_shader_debug_buffer(&mut self, mode: ShaderDebugVizMode) {
        let mut u = ShaderDebugUniform::default();
        u.debug_viz_mode = mode as u32;
        u.frame_index = self.taa_frame_count as u32;
        u.ibl_enabled = u32::from(!self.ibl_resource.is_dummy());
        u.gtao_enabled = u32::from(self.ssao_enabled);
        u.lightmap_enabled = 1;
        u.lod_bias = crate::post::tsr::texture_lod_bias(self.render_scale);
        self.staging_ring.write_immediate(
            &self.queue,
            &self.shader_debug_buffer,
            0,
            bytemuck::bytes_of(&u),
            false,
        );
    }

    /// Grows the model/prev-model buffers (doubling, up to `MAX_OBJECTS_HARD`) when a frame
    /// needs more room, rebuilding the bind groups that reference them (spec F1-08).
    /// Capacity never shrinks.
    pub(crate) fn ensure_model_capacity(&mut self, needed: usize) {
        let needed = needed.min(init::MAX_OBJECTS_HARD);
        if needed <= self.model_capacity {
            return;
        }
        let mut capacity = self.model_capacity.max(1);
        while capacity < needed {
            capacity = (capacity * 2).min(init::MAX_OBJECTS_HARD);
        }
        self.model_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("model_storage_buffer"),
            size: (std::mem::size_of::<ModelUniform>() * capacity) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.prev_model_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("prev_model_storage_buffer"),
            size: (std::mem::size_of::<[[f32; 4]; 4]>() * capacity) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.model_capacity = capacity;
        self.rebuild_model_bind_groups();
        log::info!("[Renderer] model buffers grown to {capacity} objects");
    }

    /// Rebuilds the five bind groups that reference the model buffers (same constructions
    /// as in `init.rs`) after a capacity growth replaced them.
    fn rebuild_model_bind_groups(&mut self) {
        self.model_bind_group = self.shared_layouts.create_model_bind_group(
            &self.device,
            &self.model_buffer,
            &self.prev_model_buffer,
            &self.forward_velocity_buffer,
        );
        self.shadow_model_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow_model_bg"),
            layout: &self.shadow_pass.model_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: self.model_buffer.as_entire_binding(),
            }],
        });
        self.normal_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("normal_bind_group"),
            layout: &self.normal_pass.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.model_buffer.as_entire_binding(),
                },
            ],
        });
        self.object_velocity_bg = self.object_velocity_pass.create_bind_group(
            &self.device,
            &self.camera_buffer,
            &self.model_buffer,
            &self.prev_model_buffer,
            &self.velocity_pass.uniform_buffer,
        );
        self.vsm_pageinfo_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vsm_pageinfo_bg_dyn"),
            layout: &self.vsm_depth_pass.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.model_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.vsm_pageinfo_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(256),
                    }),
                },
            ],
        });
    }

    /// Writes the model matrices of `objects` into the model buffer.
    pub fn update_model_buffer(&mut self, objects: &[RenderObject]) {
        self.ensure_model_capacity(objects.len());
        let objects = &objects[..objects.len().min(self.model_capacity)];
        self.model_uniform_scratch.clear();
        self.model_uniform_scratch.reserve(objects.len());
        for obj in objects {
            let m3 = Mat3::from_cols(
                obj.model_matrix.x_axis.truncate(),
                obj.model_matrix.y_axis.truncate(),
                obj.model_matrix.z_axis.truncate(),
            );
            let nt = m3.inverse().transpose();
            let (bounds_min, bounds_extent) = self
                .registry
                .mesh_by_slot(obj.mesh_index)
                .map(|m| bounds_vectors(&m.local_bounds))
                .unwrap_or(([0.0; 4], [1.0, 1.0, 1.0, 0.0]));
            // The w components are free: the normal prepass reads roughness and metallic there.
            // Missing material: fully rough and dielectric, so no reflection is drawn.
            let (roughness, metallic) =
                self.registry
                    .legacy_material(obj.material_index)
                    .map_or((1.0, 0.0), |m| {
                        // +2.0 marks a subsurface material for the SSS blur (see normal.wgsl).
                        let sss = if m.subsurface.is_some_and(|p| p.wrap > 0.0) {
                            2.0
                        } else {
                            0.0
                        };
                        (m.roughness + sss, m.metallic)
                    });
            self.model_uniform_scratch.push(ModelUniform {
                model: obj.model_matrix.to_cols_array_2d(),
                normal_matrix: [
                    nt.x_axis.extend(0.0).to_array(),
                    nt.y_axis.extend(0.0).to_array(),
                    nt.z_axis.extend(0.0).to_array(),
                ],
                color: obj.color,
                bounds_min: with_w(bounds_min, roughness),
                bounds_extent: with_w(bounds_extent, metallic),
            });
        }
        // Scratch slice goes straight to the ring — no full-buffer copy (F12-06).
        self.staging_ring.write_immediate(
            &self.queue,
            &self.model_buffer,
            0,
            bytemuck::cast_slice(&self.model_uniform_scratch),
            false,
        );
        if self.forward_gpu_cull {
            let max_slot = objects.iter().map(|o| o.mesh_index).max().unwrap_or(0);
            let index_counts: Vec<u32> = (0..=max_slot)
                .map(|s| self.registry.mesh_by_slot(s).map_or(0, |m| m.index_count))
                .collect();
            self.forward_cull.fill(&self.queue, objects, &index_counts);
        }
    }

    /// Updates cluster light assignments. Call this when lights change or camera is updated.
    ///
    /// Must be called **after** `update_camera_buffer()` so that `camera_uniform.camera_pos`
    /// already holds the correct world-space camera position for this frame.
    pub fn update_cluster_lights(&mut self, lights: &[crate::light::PointLight], camera: &Camera) {
        self.current_point_lights.clear();
        self.current_point_lights.extend_from_slice(lights);
        let cp = self.camera_uniform.camera_pos;
        let cam_pos = redox_math::Vec3::new(cp[0], cp[1], cp[2]);
        self.cluster_manager.update_clusters(
            lights,
            camera,
            cam_pos,
            Mat4::from_cols_array_2d(&self.camera_uniform.view_proj),
            &self.device,
            &self.queue,
        );
    }

    /// Returns cluster manager for GPU cluster buffer bindings (if needed).
    pub fn cluster_manager(&self) -> &ClusterManager {
        &self.cluster_manager
    }

    // ── Virtual Geometry ──────────────────────────────────────────────────────

    /// Initialise the Virtual Geometry subsystem with the given config.
    ///
    /// Call once after `RenderContext::new`.  After this, `vg_system` is
    /// `Some` and VG assets / instances can be registered.
    pub fn init_virtual_geometry(&mut self, config: VGConfig) {
        // Use HDR format since VG objects are rendered into the HDR buffer in the forward pass
        let hdr_fmt = wgpu::TextureFormat::Rgba16Float;
        let depth_fmt = crate::pass::forward::DEPTH_FORMAT;
        let vg = VGSystem::new(
            &self.device,
            config,
            &self.camera_buffer,
            hdr_fmt,
            depth_fmt,
        );
        let mut vg = vg;
        for (slot, &masked) in self.material_alpha_test.iter().enumerate() {
            // Double-sided legacy materials added before VG init must be excluded too
            // (MAT-08 hole): the add-material path marks them, this loop covers materials
            // that already existed when `init_virtual_geometry` runs.
            let double_sided = self
                .registry
                .legacy_material(slot)
                .is_some_and(|m| m.double_sided);
            if masked || double_sided {
                vg.mark_alpha_tested_material(slot as u32);
            }
        }
        self.vg_system = Some(vg);
        self.rebuild_vg_bind_groups();
    }

    /// Register a mesh as a VG asset, returning its [`VGAssetId`].
    ///
    /// Requires `init_virtual_geometry` to have been called first.
    pub fn register_vg_mesh(
        &mut self,
        mesh: &crate::mesh::Mesh,
        material_index: u32,
    ) -> Option<VGAssetId> {
        self.vg_system
            .as_mut()?
            .register_mesh(mesh, material_index, &self.queue)
    }

    /// Prepare the VG system for this frame and synchronise transforms from ECS.
    ///
    /// Must be called each frame before `render_frame`.
    pub fn prepare_vg_frame(&mut self, world: &mut redox_ecs::world::World) {
        let vg = match self.vg_system.as_mut() {
            Some(v) => v,
            None => return,
        };

        // Phase 1: collect VG entities via query (not all_entities scan).
        type Entity = redox_ecs::Entity;
        self.vg_sync_scratch.clear();
        for (entity, vm, transform) in world
            .query::<(Entity, &VirtualMesh, &Transform)>()
            .iter(world)
        {
            self.vg_sync_scratch.push((
                entity,
                transform.matrix().to_cols_array_2d(),
                vm.instance_handle,
                vm.asset_id,
            ));
        }

        // Phase 2: apply updates and spawn new instances, then write back handles
        self.vg_new_handles_scratch.clear();
        for (entity, mat, handle_opt, asset_id) in &self.vg_sync_scratch {
            if let Some(handle) = *handle_opt {
                vg.update_instance_transform(handle, *mat);
            } else if let Some(handle) = vg.spawn_instance(*asset_id, *mat) {
                self.vg_new_handles_scratch.push((*entity, handle));
            }
        }
        // Phase 3: write back newly assigned instance handles (drained so
        // the scratch buffer keeps its capacity for the next frame).
        for (entity, handle) in self.vg_new_handles_scratch.drain(..) {
            if let Some(vm_mut) = world.get_component_mut::<VirtualMesh>(entity) {
                vm_mut.instance_handle = Some(handle);
            }
        }

        // Run CPU culling and upload draw commands
        let vp = self.camera_uniform.view_proj;
        let cam_pos = redox_math::Vec3::from_array([
            self.camera_uniform.camera_pos[0],
            self.camera_uniform.camera_pos[1],
            self.camera_uniform.camera_pos[2],
        ]);
        // Recover vertical FOV from projection matrix (perspective RH [0,1]).
        let fov_y = 2.0 * (1.0 / self.camera_uniform.proj[1][1]).atan();
        vg.prepare_frame(&self.queue, &vp, cam_pos, fov_y);
    }
}
