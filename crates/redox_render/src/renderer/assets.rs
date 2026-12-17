//! Mesh / texture / material upload and asset-handle lookup.

use super::*;
use crate::memory_budget::MemoryCategory;
use crate::mesh::Vertex;

/// Upload rejected because the category memory limit would be exceeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadRejected {
    /// Category that ran out of budget.
    pub category: MemoryCategory,
}

impl Renderer {
    pub fn mesh_upload_bytes(mesh: &Mesh, compressed: bool) -> u64 {
        let vertex_bytes = if compressed {
            compress_vertices(&mesh.vertices, &mesh.aabb).len() as u64
        } else {
            (mesh.vertices.len() * std::mem::size_of::<Vertex>()) as u64
        };
        let index_bytes = mesh.indices.len() as u64 * 4;
        vertex_bytes + index_bytes
    }

    /// Uploads a CPU [`Mesh`] when it fits the memory budget.
    pub fn try_upload_mesh(&mut self, mesh: &Mesh) -> Result<usize, UploadRejected> {
        let bytes = Self::mesh_upload_bytes(mesh, self.use_compressed_vertices);
        if !self.memory_would_fit(MemoryCategory::Meshes, bytes) {
            self.log_memory_reject(MemoryCategory::Meshes, "mesh upload");
            return Err(UploadRejected {
                category: MemoryCategory::Meshes,
            });
        }
        let vertex_bytes: Vec<u8> = if self.use_compressed_vertices {
            let compressed = compress_vertices(&mesh.vertices, &mesh.aabb);
            bytemuck::cast_slice(&compressed).to_vec()
        } else {
            bytemuck::cast_slice(&mesh.vertices).to_vec()
        };
        let vb = buffer::create_vertex_buffer(&self.device, "mesh_vb", &vertex_bytes);
        let ib = buffer::create_index_buffer(
            &self.device,
            "mesh_ib",
            bytemuck::cast_slice(&mesh.indices),
        );
        Ok(self.registry.insert_mesh_slot(GpuMesh {
            vertex_buffer: vb,
            index_buffer: ib,
            index_count: mesh.index_count(),
            local_bounds: mesh.aabb,
        }))
    }

    /// Uploads a CPU [`Mesh`] to the GPU and returns its slot index (`usize::MAX` on budget rejection).
    pub fn upload_mesh(&mut self, mesh: &Mesh) -> usize {
        self.try_upload_mesh(mesh).unwrap_or(usize::MAX)
    }

    /// Like [`Self::upload_mesh`], but carries per-vertex colours (RGBA linear) into the
    /// compressed vertex stream; the forward shader multiplies them into the base colour
    /// (spec F3-02, HLOD proxies). `colors` has one entry per vertex; missing entries are
    /// white. Falls back to a plain upload when compressed vertices are off (colours lost).
    pub fn upload_mesh_with_colors(&mut self, mesh: &Mesh, colors: &[[f32; 4]]) -> usize {
        if !self.use_compressed_vertices {
            return self.upload_mesh(mesh);
        }
        let bytes = Self::mesh_upload_bytes(mesh, true);
        if !self.memory_would_fit(MemoryCategory::Meshes, bytes) {
            self.log_memory_reject(MemoryCategory::Meshes, "mesh upload");
            return usize::MAX;
        }
        let compressed = crate::mesh::compress::compress_vertices_with_colors(
            &mesh.vertices,
            &mesh.aabb,
            colors,
        );
        let vertex_bytes: Vec<u8> = bytemuck::cast_slice(&compressed).to_vec();
        let vb = buffer::create_vertex_buffer(&self.device, "mesh_vb", &vertex_bytes);
        let ib = buffer::create_index_buffer(
            &self.device,
            "mesh_ib",
            bytemuck::cast_slice(&mesh.indices),
        );
        self.registry.insert_mesh_slot(GpuMesh {
            vertex_buffer: vb,
            index_buffer: ib,
            index_count: mesh.index_count(),
            local_bounds: mesh.aabb,
        })
    }

    /// Overwrites the vertices of an uploaded mesh in place (skinning, morphing).
    ///
    /// Positions are quantised against the bounds the mesh was uploaded with, so deformed
    /// vertices must stay inside them. Returns `false` (and writes nothing) when `slot` is
    /// unknown or `vertices` has a different length than the uploaded mesh.
    pub fn update_mesh_vertices(&self, slot: usize, vertices: &[Vertex]) -> bool {
        let Some(gpu) = self.registry.mesh_by_slot(slot) else {
            return false;
        };
        let bytes: Vec<u8> = if self.use_compressed_vertices {
            bytemuck::cast_slice(&compress_vertices(vertices, &gpu.local_bounds)).to_vec()
        } else {
            bytemuck::cast_slice(vertices).to_vec()
        };
        if bytes.len() as u64 != gpu.vertex_buffer.size() {
            return false;
        }
        self.queue.write_buffer(&gpu.vertex_buffer, 0, &bytes);
        true
    }

    /// Blocking readback of a mesh slot's vertex buffer (tests and tools). `None` for an unknown
    /// slot or when the mapping fails.
    pub fn read_mesh_vertex_bytes(&self, slot: usize) -> Option<Vec<u8>> {
        let source = &self.registry.mesh_by_slot(slot)?.vertex_buffer;
        let size = source.size();
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh_vertex_readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("mesh_vertex_readback"),
            });
        encoder.copy_buffer_to_buffer(source, 0, &staging, 0, size);
        self.queue.submit(Some(encoder.finish()));
        let (tx, rx) = std::sync::mpsc::channel();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().ok()?.ok()?;
        let bytes = staging.slice(..).get_mapped_range().ok()?.to_vec();
        staging.unmap();
        Some(bytes)
    }

    /// Vertex buffer of a mesh slot (target of the GPU skinning pass).
    pub(crate) fn mesh_vertex_buffer(&self, slot: usize) -> Option<&wgpu::Buffer> {
        self.registry.mesh_by_slot(slot).map(|m| &m.vertex_buffer)
    }

    /// The shared GPU skinning pipeline, created on first use.
    pub(crate) fn skin_pipeline(&self) -> &crate::skinning_gpu::SkinPipeline {
        self.skin_pipeline
            .get_or_init(|| crate::skinning_gpu::SkinPipeline::new(&self.device))
    }

    /// Stores a material, creates its GPU resources, and returns its index.
    pub fn add_material(&mut self, material: Material) -> usize {
        self.add_material_impl(material, false)
    }

    fn build_material_layer_texture(&self, material: &Material, from_pool: bool) -> wgpu::Texture {
        self.build_material_layer_with_albedo(material, from_pool, None)
    }

    fn build_material_layer_with_albedo(
        &self,
        material: &Material,
        from_pool: bool,
        replacement_albedo: Option<&Texture>,
    ) -> wgpu::Texture {
        let white = self
            .registry
            .legacy_texture(0)
            .expect("fallback texture index 0");
        let albedo = match material.texture_index {
            Some(i) if from_pool => self
                .registry
                .texture_at(i)
                .map(|s| &s.texture)
                .unwrap_or(white),
            Some(i) => self.registry.legacy_texture(i).unwrap_or(white),
            None => white,
        };
        let normal = match material.normal_texture_index {
            Some(i) if from_pool => self
                .registry
                .texture_at(i)
                .map(|s| &s.texture)
                .unwrap_or(&self.fallback_normal),
            Some(i) => self
                .registry
                .legacy_texture(i)
                .unwrap_or(&self.fallback_normal),
            None => &self.fallback_normal,
        };
        let mr = match material.mr_texture_index {
            Some(i) if from_pool => self
                .registry
                .texture_at(i)
                .map(|s| &s.texture)
                .unwrap_or(&self.fallback_mr),
            Some(i) => self.registry.legacy_texture(i).unwrap_or(&self.fallback_mr),
            None => &self.fallback_mr,
        };
        let lightmap = &self.fallback_lightmap;
        crate::material_layers::build_material_layer_array(
            &self.device,
            &self.queue,
            replacement_albedo.unwrap_or(albedo),
            normal,
            mr,
            lightmap,
            "material_layers",
        )
    }

    fn build_material_bind_group(
        &self,
        buffer: &wgpu::Buffer,
        layer_texture: &wgpu::Texture,
    ) -> wgpu::BindGroup {
        let layers_view = crate::material_layers::material_layer_array_view(
            layer_texture,
            "material_layers_bg_view",
        );
        self.pbr_pass.create_material_bind_group(
            &self.device,
            buffer,
            &layers_view,
            &self.common_sampler,
        )
    }

    fn add_material_impl(&mut self, material: Material, from_pool: bool) -> usize {
        let uniform = material.to_uniform(&self.device);
        let buffer = buffer::create_uniform_buffer(
            &self.device,
            "material_uniform",
            bytemuck::bytes_of(&uniform),
        );
        let layer_texture = self.build_material_layer_texture(&material, from_pool);
        let bind_group = self.build_material_bind_group(&buffer, &layer_texture);
        let masked = material.alpha_test || material.alpha_cutoff.is_some();
        self.material_alpha_test.push(masked);
        // VG resolves back faces away, so double-sided materials stay on the classic path.
        let keeps_classic_path = masked || material.double_sided || material.straight_alpha;
        if material.refraction.is_some() {
            self.refractive_materials += 1;
        }
        if material.subsurface.is_some_and(|p| p.wrap > 0.0) && !self.sss_seen {
            self.sss_seen = true;
            if self.post_fx_settings.sss.is_none() {
                self.post_fx_settings.sss = Some(crate::post::sss::SssSettings::default());
            }
        }
        let idx =
            self.registry
                .push_legacy_material(material.clone(), buffer, layer_texture, bind_group);
        self.ensure_instance_slots(idx, &material);
        if keeps_classic_path && let Some(vg) = self.vg_system.as_mut() {
            vg.mark_alpha_tested_material(idx as u32);
        }
        self.registry.legacy_material_from_pool.push(from_pool);
        self.material_blend_flags.push(if material.straight_alpha {
            BlendMode::Alpha
        } else {
            BlendMode::Opaque
        });
        self.vg_bind_groups_dirty = true;
        idx
    }

    /// Rebuilds the bind groups of the asset-flow materials that sample the pool texture in
    /// `texture_slot`. Call it after that texture got a new view (streaming).
    pub fn refresh_materials_using_texture(&mut self, texture_slot: usize) {
        let users: Vec<usize> = self
            .registry
            .legacy_materials()
            .iter()
            .enumerate()
            .filter(|(i, m)| {
                self.registry
                    .legacy_material_from_pool
                    .get(*i)
                    .copied()
                    .unwrap_or(false)
                    && [m.texture_index, m.normal_texture_index, m.mr_texture_index]
                        .contains(&Some(texture_slot))
            })
            .map(|(i, _)| i)
            .collect();
        for idx in users {
            let material = self.registry.legacy_materials()[idx].clone();
            let layer_texture = self.build_material_layer_texture(&material, true);
            let bind_group = {
                let buffer = &self.registry.legacy_material_uniform_buffers[idx];
                self.build_material_bind_group(buffer, &layer_texture)
            };
            self.registry.legacy_material_layer_textures[idx] = layer_texture;
            self.registry.legacy_material_bind_groups[idx] = bind_group;
        }
        self.vg_bind_groups_dirty = true;
    }

    /// Uploads a texture when it fits the memory budget.
    pub fn try_upload_texture(
        &mut self,
        bytes: &[u8],
        label: &str,
    ) -> Result<usize, UploadRejected> {
        let img = image::load_from_memory(bytes).map_err(|_| UploadRejected {
            category: MemoryCategory::Textures,
        })?;
        let incoming = crate::memory_budget::texture_size_bytes(img.width(), img.height(), 4, 1);
        if !self.memory_would_fit(MemoryCategory::Textures, incoming) {
            self.log_memory_reject(MemoryCategory::Textures, "texture upload");
            return Err(UploadRejected {
                category: MemoryCategory::Textures,
            });
        }
        let tex = Texture::from_bytes(
            &self.device,
            &self.queue,
            bytes,
            label,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        )
        .map_err(|_| UploadRejected {
            category: MemoryCategory::Textures,
        })?;
        let bg = self
            .shared_layouts
            .create_texture_bind_group(&self.device, &tex);
        Ok(self.registry.push_legacy_texture(tex, bg))
    }

    /// Uploads a texture from raw bytes and returns its index.
    pub fn upload_texture(
        &mut self,
        bytes: &[u8],
        label: &str,
    ) -> Result<usize, image::ImageError> {
        match self.try_upload_texture(bytes, label) {
            Ok(i) => Ok(i),
            Err(UploadRejected { .. }) => Err(image::ImageError::IoError(std::io::Error::new(
                std::io::ErrorKind::Other,
                "texture upload rejected by memory budget",
            ))),
        }
    }

    /// Uploads a texture with specific format (e.g. for normals/MR).
    pub fn upload_texture_with_format(
        &mut self,
        bytes: &[u8],
        label: &str,
        format: wgpu::TextureFormat,
    ) -> Result<usize, image::ImageError> {
        let tex = Texture::from_bytes(&self.device, &self.queue, bytes, label, format)?;
        let bg = self
            .shared_layouts
            .create_texture_bind_group(&self.device, &tex);
        Ok(self.registry.push_legacy_texture(tex, bg))
    }

    /// Uploads decoded RGBA8 pixels (e.g. skinned glTF images, F7-01) and
    /// returns their legacy texture index. `srgb` picks the sRGB view for
    /// colour maps; normal/MR maps upload linear. A label containing
    /// "normal" additionally gets the Toksvig derivative smoothing.
    pub fn upload_texture_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        label: &str,
        srgb: bool,
    ) -> Result<usize, image::ImageError> {
        let img = image::RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or_else(|| {
            image::ImageError::IoError(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "rgba size does not match width*height*4",
            ))
        })?;
        let format = if srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let tex = Texture::from_image(
            &self.device,
            &self.queue,
            &image::DynamicImage::ImageRgba8(img),
            label,
            format,
        )?;
        let bg = self
            .shared_layouts
            .create_texture_bind_group(&self.device, &tex);
        Ok(self.registry.push_legacy_texture(tex, bg))
    }

    fn viewport_albedo_texture(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Texture, String> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        let max = self.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max || height > max || expected != Some(rgba.len())
        {
            return Err(format!(
                "invalid viewport RGBA8 albedo {width}x{height}, {} bytes (device limit {max})",
                rgba.len()
            ));
        }
        let bytes = crate::memory_budget::texture_size_bytes(
            width,
            height,
            4,
            width.max(height).ilog2() + 1,
        );
        if !self.memory_would_fit(MemoryCategory::Textures, bytes) {
            return Err("viewport albedo upload rejected by the GPU texture budget".to_string());
        }
        Ok(Texture::upload_2d(
            &self.device,
            &self.queue,
            width,
            height,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            rgba,
            4,
            "editor_gltf_albedo",
        ))
    }

    /// Creates a material with a private RGBA8 sRGB albedo slot for the viewport.
    /// The caller must not share that texture index with another material.
    pub fn create_viewport_textured_material(
        &mut self,
        mut material: Material,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<usize, String> {
        let texture = self.viewport_albedo_texture(rgba, width, height)?;
        let bg = self
            .shared_layouts
            .create_texture_bind_group(&self.device, &texture);
        let texture_slot = self.registry.push_legacy_texture(texture, bg);
        material.texture_index = Some(texture_slot);
        let material_slot = self.add_material(material);
        self.registry
            .viewport_albedos
            .insert(material_slot, texture_slot);
        Ok(material_slot)
    }

    /// Publishes a new albedo under a viewport-owned material's stable slots.
    /// Existing editor references share its logical appearance; already-submitted
    /// draw commands keep the physical resources for the previous revision.
    pub fn replace_viewport_albedo(
        &mut self,
        material_slot: usize,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let texture_slot = self
            .registry
            .viewport_albedos
            .get(&material_slot)
            .copied()
            .ok_or_else(|| "viewport does not own this material's albedo".to_string())?;
        let material = self
            .registry
            .legacy_material(material_slot)
            .cloned()
            .ok_or_else(|| "viewport material slot has no material".to_string())?;
        if material.texture_index != Some(texture_slot)
            || self.registry.legacy_material_from_pool.get(material_slot) != Some(&false)
            || self
                .registry
                .legacy_materials
                .iter()
                .enumerate()
                .any(|(idx, other)| {
                    idx != material_slot
                        && self.registry.legacy_material_from_pool.get(idx) != Some(&true)
                        && [
                            other.texture_index,
                            other.normal_texture_index,
                            other.mr_texture_index,
                        ]
                        .contains(&Some(texture_slot))
                })
        {
            return Err("viewport albedo is not exclusively owned".to_string());
        }
        // Prepare all dependent resources before publishing any slot. A rejected
        // upload or invalid binding keeps the old texture and material draw-ready.
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let oom = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let prepared = self
            .viewport_albedo_texture(rgba, width, height)
            .map(|texture| {
                let texture_bg = self
                    .shared_layouts
                    .create_texture_bind_group(&self.device, &texture);
                let layer = self.build_material_layer_with_albedo(&material, false, Some(&texture));
                let material_bg = self.build_material_bind_group(
                    &self.registry.legacy_material_uniform_buffers[material_slot],
                    &layer,
                );
                (texture, texture_bg, layer, material_bg)
            });
        let oom = pollster::block_on(oom.pop());
        let validation = pollster::block_on(validation.pop());
        if let Some(error) = oom.or(validation) {
            return Err(format!("GPU rejected viewport albedo replacement: {error}"));
        }
        let (texture, texture_bg, layer, material_bg) = prepared?;
        let previous_texture =
            std::mem::replace(&mut self.registry.legacy_textures[texture_slot], texture);
        let previous_texture_bg = std::mem::replace(
            &mut self.registry.legacy_texture_bind_groups[texture_slot],
            texture_bg,
        );
        let previous_layer = std::mem::replace(
            &mut self.registry.legacy_material_layer_textures[material_slot],
            layer,
        );
        let previous_material_bg = std::mem::replace(
            &mut self.registry.legacy_material_bind_groups[material_slot],
            material_bg,
        );
        self.vg_bind_groups_dirty = true;
        self.queue.on_submitted_work_done(move || {
            drop((
                previous_material_bg,
                previous_layer,
                previous_texture_bg,
                previous_texture,
            ));
        });
        Ok(())
    }

    // ----- Asset-handle–based upload (for redox_asset integration) -----

    /// Mesh slot of a mesh asset handle.
    pub fn get_mesh_index(&self, handle: Handle<MeshData>) -> Option<usize> {
        self.registry.mesh_index_for(handle.id())
    }

    /// Bounding box of the mesh in a slot.
    pub fn get_mesh_bounds(&self, slot: usize) -> Option<redox_math::Aabb> {
        self.registry.mesh_by_slot(slot).map(|m| m.local_bounds)
    }

    /// Texture slot of a texture asset handle.
    pub fn get_texture_index(&self, handle: Handle<TextureData>) -> Option<usize> {
        self.registry.texture_index_for(handle.id())
    }

    /// Material slot of a material asset handle.
    pub fn get_material_index(&self, handle: Handle<MaterialData>) -> Option<usize> {
        self.registry.material_index_for(handle.id())
    }

    /// Uploads a mesh asset and returns its slot.
    pub fn add_mesh_from_asset(&mut self, handle: Handle<MeshData>, mesh: &Mesh) -> Option<usize> {
        if self.registry.has_mesh(handle.id()) {
            return self.registry.mesh_index_for(handle.id());
        }
        let bytes = Self::mesh_upload_bytes(mesh, self.use_compressed_vertices);
        if !self.memory_would_fit(MemoryCategory::Meshes, bytes) {
            self.log_memory_reject(MemoryCategory::Meshes, "mesh asset upload");
            return None;
        }
        let gpu_mesh = {
            // Same vertex encoding as `upload_mesh`: the pipelines expect the compressed
            // layout whenever `use_compressed_vertices` is on.
            let vertex_bytes: Vec<u8> = if self.use_compressed_vertices {
                bytemuck::cast_slice(&compress_vertices(&mesh.vertices, &mesh.aabb)).to_vec()
            } else {
                bytemuck::cast_slice(&mesh.vertices).to_vec()
            };
            let vb = buffer::create_vertex_buffer(&self.device, "mesh_vb", &vertex_bytes);
            let ib = buffer::create_index_buffer(
                &self.device,
                "mesh_ib",
                bytemuck::cast_slice(&mesh.indices),
            );
            GpuMesh {
                vertex_buffer: vb,
                index_buffer: ib,
                index_count: mesh.index_count(),
                local_bounds: mesh.aabb,
            }
        };
        Some(self.registry.insert_mesh(handle.id(), gpu_mesh))
    }

    /// Uploads a texture asset and returns its slot.
    pub fn add_texture_from_asset(
        &mut self,
        handle: Handle<TextureData>,
        img: &image::DynamicImage,
        label: &str,
    ) -> Result<Option<usize>, image::ImageError> {
        if self.registry.has_texture(handle.id()) {
            return Ok(self.registry.texture_index_for(handle.id()));
        }
        let tex = Texture::from_image(
            &self.device,
            &self.queue,
            img,
            label,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        )?;
        let bg = self
            .shared_layouts
            .create_texture_bind_group(&self.device, &tex);
        let idx = self.registry.insert_texture(
            handle.id(),
            crate::registry::TextureSlot {
                texture: tex,
                bind_group: Some(bg),
            },
        );
        Ok(Some(idx))
    }

    /// Uploads a KTX2 texture asset (keeping its stored mips) and returns its slot.
    ///
    /// Materials refer to it through [`MaterialData::with_albedo_ktx2`] and friends. `None` when
    /// the device cannot use the format (no BC support, or a size that is not a multiple of 4);
    /// the material then falls back to its flat color.
    pub fn add_ktx2_texture_from_asset(
        &mut self,
        handle: Handle<redox_asset::Ktx2Texture>,
        ktx: &redox_asset::Ktx2Texture,
        label: &str,
    ) -> Option<usize> {
        if self.registry.has_texture(handle.id()) {
            return self.registry.texture_index_for(handle.id());
        }
        let tex = Texture::from_ktx2(&self.device, &self.queue, ktx, label)?;
        let bg = self
            .shared_layouts
            .create_texture_bind_group(&self.device, &tex);
        Some(self.registry.insert_texture(
            handle.id(),
            crate::registry::TextureSlot {
                texture: tex,
                bind_group: Some(bg),
            },
        ))
    }

    /// Uploads a material asset and returns its slot.
    pub fn add_material_from_asset(
        &mut self,
        handle: Handle<MaterialData>,
        data: &MaterialData,
    ) -> Option<usize> {
        if self.registry.has_material(handle.id()) {
            return self.registry.material_index_for(handle.id());
        }
        let texture_index = data
            .albedo_handle
            .as_ref()
            .and_then(|h| self.registry.texture_index_for(h.id()));
        let normal_texture_index = data
            .normal_handle
            .as_ref()
            .and_then(|h| self.registry.texture_index_for(h.id()));
        let mr_texture_index = data
            .mr_handle
            .as_ref()
            .and_then(|h| self.registry.texture_index_for(h.id()));
        let material = Material {
            base_color: data.base_color,
            texture_index,
            normal_texture_index,
            mr_texture_index,
            metallic: data.metallic,
            roughness: data.roughness,
            emissive: data.emissive,
            layers: data.layers,
            sheen: data.sheen,
            alpha_test: data.alpha_test,
            refraction: data.refraction,
            ..Material::solid(data.base_color)
        };
        let idx = self.add_material_impl(material, true);
        self.apply_instance_from_material_data(idx, data.graph, data.graph_params.clone());
        self.material_blend_flags[idx] = data.blend;
        self.registry.link_material_index(handle.id(), idx);
        Some(idx)
    }

    // ----- Rendering -----
}
