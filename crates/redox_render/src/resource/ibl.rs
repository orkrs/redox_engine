use crate::resource::texture::Texture;

/// Holds the pre-processed textures for IBL.
pub struct IBLResource {
    /// Diffuse irradiance cubemap view.
    pub irradiance_view: wgpu::TextureView,
    /// Prefiltered specular cubemap view.
    pub prefiltered_view: wgpu::TextureView,
    /// BRDF lookup table view.
    pub brdf_lut_view: wgpu::TextureView,
    /// The original environment cubemap view.
    pub environment_view: wgpu::TextureView, // Original cubemap
    /// Whether a real environment was loaded (`from_equirect`).
    /// `dummy()` leaves this false so consumers (e.g. the skybox pass) can
    /// skip drawing the all-black placeholder.
    env_loaded: bool,
    /// Dummy maps must stay alive: dropping them leaves the views pointing at
    /// freed GPU memory (view-dependent white/cyan flashes).
    _owned: Vec<wgpu::Texture>,
}

/// The four maps of an IBL environment as KTX2 textures.
pub struct IblKtx2 {
    /// Environment cube map.
    pub environment: redox_asset::Ktx2Texture,
    /// Diffuse irradiance cube map.
    pub irradiance: redox_asset::Ktx2Texture,
    /// Prefiltered specular cube map (one roughness level per mip).
    pub prefiltered: redox_asset::Ktx2Texture,
    /// BRDF lookup table.
    pub brdf_lut: redox_asset::Ktx2Texture,
}

/// Copies a GPU texture (all mips, layers and cube faces) into a [`redox_asset::Ktx2Texture`].
///
/// Needs `COPY_SRC` on the texture. Supports `Rgba16Float` and `Rgba8Unorm`.
pub fn read_texture_ktx2(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    cube: bool,
) -> Option<redox_asset::Ktx2Texture> {
    use redox_asset::TextureFormat as F;

    let format = match texture.format() {
        wgpu::TextureFormat::Rgba16Float => F::Rgba16Float,
        wgpu::TextureFormat::Rgba8Unorm => F::Rgba8Unorm,
        _ => return None,
    };
    let bytes_per_pixel = format.bytes_per_block() as u32;
    let (width, height) = (texture.width(), texture.height());
    let subs = texture.depth_or_array_layers();
    let mips = texture.mip_level_count();
    let faces = if cube { 6 } else { 1 };
    if !subs.is_multiple_of(faces) {
        return None;
    }

    // One buffer per (mip, sub-image), all copied by one submission.
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("ibl_readback"),
    });
    let mut jobs = Vec::new();
    for mip in 0..mips {
        let (w, h) = ((width >> mip).max(1), (height >> mip).max(1));
        let row = w * bytes_per_pixel;
        let padded = row.div_ceil(align) * align;
        for sub in 0..subs {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ibl_readback_buffer"),
                size: u64::from(padded) * u64::from(h),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: mip,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: sub },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded),
                        rows_per_image: Some(h),
                    },
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            jobs.push((mip, buffer, row, padded, h));
        }
    }
    queue.submit(Some(encoder.finish()));
    for (_, buffer, ..) in &jobs {
        buffer.slice(..).map_async(wgpu::MapMode::Read, |result| {
            result.expect("map IBL readback buffer");
        });
    }
    let _ = device.poll(wgpu::PollType::wait_indefinitely());

    let mut levels = vec![Vec::new(); mips as usize];
    for (mip, buffer, row, padded, h) in jobs {
        let mapped = buffer.slice(..).get_mapped_range().ok()?;
        for y in 0..h as usize {
            let start = y * padded as usize;
            levels[mip as usize].extend_from_slice(&mapped[start..start + row as usize]);
        }
        drop(mapped);
        buffer.unmap();
    }
    Some(redox_asset::Ktx2Texture {
        width,
        height,
        format,
        layers: subs / faces,
        faces,
        levels,
    })
}

/// Represents a Skybox (environment map).
pub struct Skybox {
    /// Cubemap texture.
    pub cubemap: wgpu::Texture,
    /// View of the cubemap.
    pub view: wgpu::TextureView,
}

/// Processor to generate IBL maps using compute shaders.
pub struct IBLProcessor {
    /// Compute pipeline that converts an equirectangular map to a cubemap.
    pub pipeline_equirect_to_cube: wgpu::ComputePipeline,
    /// Compute pipeline for the irradiance convolution.
    pub pipeline_irradiance: wgpu::ComputePipeline,
    /// Compute pipeline for the specular prefilter.
    pub pipeline_prefilter: wgpu::ComputePipeline,
    /// Compute pipeline that bakes the BRDF lookup table.
    pub pipeline_brdf_lut: wgpu::ComputePipeline,
    /// Sampler for the generated textures.
    pub sampler: wgpu::Sampler,
}

impl IBLProcessor {
    /// Creates the processor and its pipelines.
    pub fn new(device: &wgpu::Device) -> Self {
        use crate::shader::{
            BRDF_LUT_WGSL, EQUIRECT_TO_CUBE_WGSL, IRRADIANCE_CONVOLUTION_WGSL,
            PREFILTER_CONVOLUTION_WGSL, create_shader_module,
        };

        // Each entry point lives in its own shader module so that naga never
        // sees two variables at the same @group/@binding with different types.
        let equirect_shader =
            create_shader_module(device, "equirect_to_cube_shader", EQUIRECT_TO_CUBE_WGSL);
        let irradiance_shader = create_shader_module(
            device,
            "irradiance_convolution_shader",
            IRRADIANCE_CONVOLUTION_WGSL,
        );
        let prefilter_shader = create_shader_module(
            device,
            "prefilter_convolution_shader",
            PREFILTER_CONVOLUTION_WGSL,
        );
        let brdf_lut_shader = create_shader_module(device, "brdf_lut_shader", BRDF_LUT_WGSL);

        // Linear filtering with clamping and trilinear mip blending.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ibl_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let pipeline_equirect_to_cube =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                cache: crate::pipeline_cache::get(),
                label: Some("equirect_to_cube_pipeline"),
                layout: None,
                module: &equirect_shader,
                entry_point: Some("equirect_to_cubemap"),
                compilation_options: Default::default(),
            });

        let pipeline_irradiance =
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                cache: crate::pipeline_cache::get(),
                label: Some("irradiance_pipeline"),
                layout: None,
                module: &irradiance_shader,
                entry_point: Some("irradiance_convolution"),
                compilation_options: Default::default(),
            });

        let pipeline_prefilter = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            cache: crate::pipeline_cache::get(),
            label: Some("prefilter_pipeline"),
            layout: None,
            module: &prefilter_shader,
            entry_point: Some("prefilter_convolution"),
            compilation_options: Default::default(),
        });

        let pipeline_brdf_lut = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            cache: crate::pipeline_cache::get(),
            label: Some("brdf_lut_pipeline"),
            layout: None,
            module: &brdf_lut_shader,
            entry_point: Some("brdf_lut"),
            compilation_options: Default::default(),
        });

        Self {
            pipeline_equirect_to_cube,
            pipeline_irradiance,
            pipeline_prefilter,
            pipeline_brdf_lut,
            sampler,
        }
    }

    /// Converts an equirectangular HDR texture to a cubemap.
    pub fn generate_cubemap(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        equirect: &Texture,
        size: u32,
    ) -> Skybox {
        let cubemap = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ibl_cubemap"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        let view = cubemap.create_view(&wgpu::TextureViewDescriptor {
            label: Some("ibl_cubemap_view"),
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        });

        let storage_view = cubemap.create_view(&wgpu::TextureViewDescriptor {
            label: Some("ibl_cubemap_storage_view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("equirect_to_cube_bind_group"),
            layout: &self.pipeline_equirect_to_cube.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&equirect.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&storage_view),
                },
            ],
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ibl_generator_encoder"),
        });
        {
            let mut compute_pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("equirect_to_cube_pass"),
                timestamp_writes: None,
            });
            compute_pass.set_pipeline(&self.pipeline_equirect_to_cube);
            compute_pass.set_bind_group(0, &bind_group, &[]);
            compute_pass.dispatch_workgroups(size.div_ceil(8), size.div_ceil(8), 6);
        }
        queue.submit(Some(encoder.finish()));

        Skybox { cubemap, view }
    }

    /// Generates the BRDF LUT 2D texture.
    pub fn generate_brdf_lut(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let size = 512;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ibl_brdf_lut"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("brdf_lut_bind_group"),
            layout: &self.pipeline_brdf_lut.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ibl_brdf_lut_encoder"),
        });
        {
            let mut compute_pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("brdf_lut_pass"),
                timestamp_writes: None,
            });
            compute_pass.set_pipeline(&self.pipeline_brdf_lut);
            compute_pass.set_bind_group(0, &bind_group, &[]);
            compute_pass.dispatch_workgroups(size / 8, size / 8, 1);
        }
        queue.submit(Some(encoder.finish()));

        (texture, view)
    }

    /// Generates the irradiance map from an environmental cubemap.
    pub fn generate_irradiance_map(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        skybox_view: &wgpu::TextureView,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let size = 32; // Irradiance maps are low resolution
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ibl_irradiance_map"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        let storage_view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("irradiance_bind_group"),
            layout: &self.pipeline_irradiance.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(skybox_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        // Wait, I need a separate bind group for the output if I used @group(1) in shader
        let output_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("irradiance_output_bind_group"),
            layout: &self.pipeline_irradiance.get_bind_group_layout(1),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&storage_view),
            }],
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ibl_irradiance_encoder"),
        });
        {
            let mut compute_pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("irradiance_pass"),
                timestamp_writes: None,
            });
            compute_pass.set_pipeline(&self.pipeline_irradiance);
            compute_pass.set_bind_group(0, &bind_group, &[]);
            compute_pass.set_bind_group(1, &output_bind_group, &[]);
            compute_pass.dispatch_workgroups(size / 8, size / 8, 6);
        }
        queue.submit(Some(encoder.finish()));

        let cube = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        });
        (texture, cube)
    }

    /// Generates the pre-filtered environment map (Specular IBL).
    pub fn generate_prefiltered_map(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        skybox_view: &wgpu::TextureView,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let size = 128;
        let mip_levels = 5;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ibl_prefiltered_map"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 6,
            },
            mip_level_count: mip_levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("prefilter_bind_group"),
            layout: &self.pipeline_prefilter.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(skybox_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        for mip in 0..mip_levels {
            let mip_size = size >> mip;
            let roughness = mip as f32 / (mip_levels - 1) as f32;

            let storage_view = texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some(&format!("prefilter_mip_{mip}_storage_view")),
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                base_mip_level: mip,
                mip_level_count: Some(1),
                ..Default::default()
            });

            let output_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&format!("prefilter_mip_{mip}_output_bind_group")),
                layout: &self.pipeline_prefilter.get_bind_group_layout(1),
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&storage_view),
                }],
            });

            let roughness_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("prefilter_roughness_buffer"),
                size: 4,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&roughness_buffer, 0, bytemuck::cast_slice(&[roughness]));

            let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("prefilter_uniform_bind_group"),
                layout: &self.pipeline_prefilter.get_bind_group_layout(2),
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: roughness_buffer.as_entire_binding(),
                }],
            });

            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ibl_prefilter_encoder"),
            });
            {
                let mut compute_pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some(&format!("prefilter_mip_{mip}_pass")),
                    timestamp_writes: None,
                });
                compute_pass.set_pipeline(&self.pipeline_prefilter);
                compute_pass.set_bind_group(0, &bind_group, &[]);
                compute_pass.set_bind_group(1, &output_bind_group, &[]);
                compute_pass.set_bind_group(2, &uniform_bind_group, &[]);
                compute_pass.dispatch_workgroups(mip_size.div_ceil(8), mip_size.div_ceil(8), 6);
            }
            queue.submit(Some(encoder.finish()));
        }

        let cube = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("ibl_prefiltered_view"),
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        });
        (texture, cube)
    }
}

impl IBLResource {
    /// Owned cubemap texture+view for regeneration after a processor reload (F2-10).
    /// `None` for the dummy placeholder.
    pub fn cubemap(&self) -> Option<(wgpu::Texture, wgpu::TextureView)> {
        if !self.env_loaded || self._owned.len() != 4 {
            return None;
        }
        Some((self._owned[0].clone(), self.environment_view.clone()))
    }

    /// Generates a full IBL resource from an equirectangular HDR texture.
    pub fn from_equirect(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        processor: &IBLProcessor,
        equirect: &Texture,
    ) -> Self {
        let skybox = processor.generate_cubemap(device, queue, equirect, 1024);
        Self::from_skybox(device, queue, processor, skybox)
    }

    /// Generates the convolved IBL maps from an existing cube map (equirect-converted or the
    /// procedural sky, see `crate::sky`).
    pub fn from_skybox(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        processor: &IBLProcessor,
        skybox: Skybox,
    ) -> Self {
        let (irradiance_tex, irradiance) =
            processor.generate_irradiance_map(device, queue, &skybox.view);
        let (prefiltered_tex, prefiltered) =
            processor.generate_prefiltered_map(device, queue, &skybox.view);
        let (brdf_tex, brdf_lut) = processor.generate_brdf_lut(device, queue);

        Self {
            irradiance_view: irradiance,
            prefiltered_view: prefiltered,
            brdf_lut_view: brdf_lut,
            environment_view: skybox.view,
            env_loaded: true,
            _owned: vec![skybox.cubemap, irradiance_tex, prefiltered_tex, brdf_tex],
        }
    }

    /// Builds an IBL resource from baked KTX2 textures (see [`Self::export_ktx2`]).
    ///
    /// `environment`, `irradiance` and `prefiltered` must be cube maps, `brdf_lut` a plain 2D
    /// texture. Fails with a message otherwise.
    pub fn from_ktx2(
        environment: Texture,
        irradiance: Texture,
        prefiltered: Texture,
        brdf_lut: Texture,
    ) -> Result<Self, String> {
        use wgpu::TextureViewDimension as D;
        for (name, texture, expected) in [
            ("environment", &environment, D::Cube),
            ("irradiance", &irradiance, D::Cube),
            ("prefiltered", &prefiltered, D::Cube),
            ("brdf_lut", &brdf_lut, D::D2),
        ] {
            if texture.view_dimension != expected {
                return Err(format!(
                    "IBL {name} must be {expected:?}, got {:?}",
                    texture.view_dimension
                ));
            }
        }
        Ok(Self {
            irradiance_view: irradiance.view.clone(),
            prefiltered_view: prefiltered.view.clone(),
            brdf_lut_view: brdf_lut.view.clone(),
            environment_view: environment.view.clone(),
            env_loaded: true,
            _owned: vec![
                environment.texture,
                irradiance.texture,
                prefiltered.texture,
                brdf_lut.texture,
            ],
        })
    }

    /// Reads the generated maps back from the GPU as KTX2 textures (RGBA16F or RGBA8, all mips),
    /// so they can be saved once and loaded with [`Self::from_ktx2`] next time.
    ///
    /// `None` for the dummy placeholder or when a map has a format KTX2 export does not know.
    pub fn export_ktx2(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<IblKtx2> {
        if !self.env_loaded || self._owned.len() != 4 {
            return None;
        }
        let [env, irradiance, prefiltered, brdf] = &self._owned[..] else {
            return None;
        };
        Some(IblKtx2 {
            environment: read_texture_ktx2(device, queue, env, true)?,
            irradiance: read_texture_ktx2(device, queue, irradiance, true)?,
            prefiltered: read_texture_ktx2(device, queue, prefiltered, true)?,
            brdf_lut: read_texture_ktx2(device, queue, brdf, false)?,
        })
    }

    /// Returns true while no real environment has been loaded
    /// (i.e. [`Self::dummy`] is in place and the env cubemap is black).
    pub fn is_dummy(&self) -> bool {
        !self.env_loaded
    }

    /// Creates a dummy (all-black) IBL resource used before any environment is set.
    ///
    /// Textures stay alive and are cleared to zero. Uninitialized cubemap faces
    /// flash the whole scene white/cyan as the camera samples different directions.
    pub fn dummy(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let tex_usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        let dummy_lut = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dummy_ibl_brdf_lut"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: tex_usage,
            view_formats: &[],
        });

        let dummy_irradiance_cube = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dummy_ibl_irradiance"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: tex_usage,
            view_formats: &[],
        });

        let dummy_prefiltered_cube = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dummy_ibl_prefiltered"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: tex_usage,
            view_formats: &[],
        });

        let dummy_env_cube = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dummy_ibl_env"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: tex_usage,
            view_formats: &[],
        });

        write_black_2d(queue, &dummy_lut);
        write_black_cube(queue, &dummy_irradiance_cube);
        write_black_cube(queue, &dummy_prefiltered_cube);
        write_black_cube(queue, &dummy_env_cube);

        let cube_view_desc = wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        };

        Self {
            irradiance_view: dummy_irradiance_cube.create_view(&cube_view_desc),
            prefiltered_view: dummy_prefiltered_cube.create_view(&cube_view_desc),
            brdf_lut_view: dummy_lut.create_view(&wgpu::TextureViewDescriptor::default()),
            environment_view: dummy_env_cube.create_view(&cube_view_desc),
            env_loaded: false,
            _owned: vec![
                dummy_lut,
                dummy_irradiance_cube,
                dummy_prefiltered_cube,
                dummy_env_cube,
            ],
        }
    }
}

fn write_black_2d(queue: &wgpu::Queue, tex: &wgpu::Texture) {
    let row = vec![0u8; wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize];
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &row,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
}

fn write_black_cube(queue: &wgpu::Queue, tex: &wgpu::Texture) {
    let row = vec![0u8; wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize];
    for layer in 0..6u32 {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &row,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }
}
