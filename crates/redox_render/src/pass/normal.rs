//! Normal and Depth pre-pass.
//!
//! Renders world-space normals and linear depth to an RGBA16 texture.
//! This data is used by SSAO and other post-processing effects.

use crate::mesh::CompressedVertex;
use crate::pass::forward::DEPTH_FORMAT;
use crate::shader::{NORMAL_WGSL, create_shader_with_vertex_decode};

/// Format of the material surface target: r = roughness, g = metallic.
pub const SURFACE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// View distance that maps to 1.0 in the normal target's alpha (`linear_depth = view_z / FAR`).
/// Must match `FAR` in `shaders/normal.wgsl`.
pub const NORMAL_DEPTH_RANGE: f32 = 1000.0;

/// Pass that renders view-space normals and depth before shading.
pub struct NormalPass {
    /// Render pipeline.
    pub pipeline: wgpu::RenderPipeline,
    /// Deterministic alpha-mask variant.
    pub masked: wgpu::RenderPipeline,
    /// Alpha mask with backface normals enabled for double-sided materials.
    pub masked_double_sided: wgpu::RenderPipeline,
    /// Layout of the bind group.
    pub bind_group_layout: wgpu::BindGroupLayout,
}

impl NormalPass {
    pub(crate) fn mask_binding<'a>(
        &'a self,
        registry: &'a crate::registry::GpuRegistry,
        slot: usize,
    ) -> Option<(&'a wgpu::RenderPipeline, &'a wgpu::BindGroup)> {
        let material = registry.legacy_material(slot)?;
        material.alpha_cutoff?;
        let pipeline = if material.double_sided {
            &self.masked_double_sided
        } else {
            &self.masked
        };
        Some((pipeline, registry.legacy_material_bind_group(slot)?))
    }

    pub(crate) fn can_batch(registry: &crate::registry::GpuRegistry, a: usize, b: usize) -> bool {
        a == b
            || [a, b].into_iter().all(|slot| {
                registry
                    .legacy_material(slot)
                    .is_none_or(|material| material.alpha_cutoff.is_none())
            })
    }

    /// Creates the pass with the given normal target format.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        material_bgl: &wgpu::BindGroupLayout,
    ) -> Self {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("normal_pass_bgl"),
            entries: &[
                // Global (Camera)
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // Models (Storage)
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("normal_pipeline_layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let shader = create_shader_with_vertex_decode(device, "normal_shader", NORMAL_WGSL);

        let masked_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("normal_masked_pipeline_layout"),
            bind_group_layouts: &[Some(&bind_group_layout), Some(material_bgl)],
            immediate_size: 0,
        });
        let make_pipeline = |label, layout, entry, cull_mode| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: crate::pipeline_cache::get(),
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(CompressedVertex::buffer_layout())],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    targets: &[
                        Some(wgpu::ColorTargetState {
                            format,
                            blend: Some(wgpu::BlendState::REPLACE),
                            write_mask: wgpu::ColorWrites::ALL,
                        }),
                        Some(wgpu::ColorTargetState {
                            format: SURFACE_FORMAT,
                            blend: Some(wgpu::BlendState::REPLACE),
                            write_mask: wgpu::ColorWrites::ALL,
                        }),
                    ],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
            })
        };

        Self {
            pipeline: make_pipeline(
                "normal_pipeline",
                &pipeline_layout,
                "fs_main",
                Some(wgpu::Face::Back),
            ),
            masked: make_pipeline(
                "normal_masked",
                &masked_layout,
                "fs_masked",
                Some(wgpu::Face::Back),
            ),
            masked_double_sided: make_pipeline(
                "normal_masked_double_sided",
                &masked_layout,
                "fs_masked",
                None,
            ),
            bind_group_layout,
        }
    }
}
