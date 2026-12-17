//! Lightweight pass contexts for multi-threaded command-buffer recording.

use redox_math::Mat4;

use super::batching;
use crate::matgraph_cache::MaterialGraphs;
use crate::matgraph_passes::{GraphPass, batch_compatible};
use crate::pass::normal::NormalPass;
use crate::pass::shadow::ShadowPass;
use crate::pass::vg_resolve::VgShadowPass;
use crate::registry::GpuRegistry;
use crate::systems::RenderObject;
use crate::virtual_geometry::runtime::VGSystem;

/// Clone-friendly handles for the depth/normal prepass.
pub struct PrepassContext<'a> {
    pub device: &'a wgpu::Device,
    pub normal_pass: &'a NormalPass,
    pub normal_bind_group: &'a wgpu::BindGroup,
    pub normal_view: &'a wgpu::TextureView,
    /// Material surface target (roughness, metallic).
    pub surface_view: &'a wgpu::TextureView,
    pub depth_view: &'a wgpu::TextureView,
    pub registry: &'a GpuRegistry,
    /// Graph slots of the prepass (MAT-02); `None` when no graph is bound.
    pub graphs: Option<&'a MaterialGraphs>,
}

/// Records the normal + depth prepass into a fresh command buffer.
pub fn record_normal_prepass(
    ctx: &PrepassContext<'_>,
    objects: &[RenderObject],
    vis: &[bool],
) -> wgpu::CommandBuffer {
    let mut encoder = ctx
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("prepass_encoder"),
        });

    let mut normal_render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("normal_pass_parallel"),
        color_attachments: &[
            Some(wgpu::RenderPassColorAttachment {
                depth_slice: None,
                view: ctx.normal_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            }),
            Some(wgpu::RenderPassColorAttachment {
                depth_slice: None,
                view: ctx.surface_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 1.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            }),
        ],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: ctx.depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    normal_render_pass.set_pipeline(&ctx.normal_pass.pipeline);
    normal_render_pass.set_bind_group(0, ctx.normal_bind_group, &[]);
    let mut on_special = false;
    for run in batching::runs(
        objects.len(),
        |i| i < vis.len() && vis[i] && !ctx.registry.skips_opaque_pass(objects[i].material_index),
        |a, b| {
            objects[a].mesh_index == objects[b].mesh_index
                && crate::pass::normal::NormalPass::can_batch(
                    ctx.registry,
                    objects[a].material_index,
                    objects[b].material_index,
                )
                && batch_compatible(
                    ctx.graphs,
                    objects[a].material_index,
                    objects[b].material_index,
                )
        },
    ) {
        let material = objects[run.start as usize].material_index;
        match ctx
            .graphs
            .and_then(|graphs| graphs.pass_binding(material, GraphPass::Depth))
        {
            Some((pipeline, params)) => {
                normal_render_pass.set_pipeline(pipeline);
                normal_render_pass.set_bind_group(GraphPass::Depth.params_group(), params, &[]);
                on_special = true;
            }
            None => {
                if let Some((pipeline, params)) =
                    ctx.normal_pass.mask_binding(ctx.registry, material)
                {
                    normal_render_pass.set_pipeline(pipeline);
                    normal_render_pass.set_bind_group(1, params, &[]);
                    on_special = true;
                } else if on_special {
                    normal_render_pass.set_pipeline(&ctx.normal_pass.pipeline);
                    on_special = false;
                }
            }
        }
        if let Some(gpu_mesh) = ctx
            .registry
            .mesh_by_slot(objects[run.start as usize].mesh_index)
        {
            normal_render_pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
            normal_render_pass
                .set_index_buffer(gpu_mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            normal_render_pass.draw_indexed(0..gpu_mesh.index_count, 0, run);
        }
    }
    drop(normal_render_pass);

    encoder.finish()
}

/// Frustum visibility scratch helper (shared by prepass scheduling).
pub fn compute_main_visibility(
    view_proj: &[[f32; 4]; 4],
    objects: &[RenderObject],
    out: &mut Vec<bool>,
) {
    let frustum = redox_math::Frustum::from_view_projection(Mat4::from_cols_array_2d(view_proj));
    out.clear();
    out.reserve(objects.len());
    for o in objects {
        out.push(frustum.intersects_aabb(&o.bounds));
    }
}

/// One point-light caster's atlas job (matrices already uploaded).
pub struct AtlasCasterJob {
    pub face_base: usize,
    pub tile_base: u32,
    pub face_vis: [Vec<bool>; 6],
}

pub struct AtlasContext<'a> {
    pub device: &'a wgpu::Device,
    pub shadow_pass: &'a ShadowPass,
    pub shadow_model_bind_group: &'a wgpu::BindGroup,
    pub face_matrix_bgs: &'a [wgpu::BindGroup],
    pub atlas_view: &'a wgpu::TextureView,
    pub vg_shadow_pass: &'a VgShadowPass,
    pub vg_shadow_instances_bg: &'a wgpu::BindGroup,
    pub registry: &'a GpuRegistry,
    /// Graph slots of the shadow atlas (MAT-02); `None` when no graph is bound.
    pub graphs: Option<&'a MaterialGraphs>,
    /// Alpha-tested caster pipeline (MAT-06).
    pub masked: &'a crate::shadow::masked::MaskedShadow,
    /// Per material slot: masked caster.
    pub alpha_test: &'a [bool],
}

/// Whether `material` casts alpha-tested shadows.
fn is_masked(alpha_test: &[bool], material: usize) -> bool {
    alpha_test.get(material).copied().unwrap_or(false)
}

pub fn record_point_atlas_shadows(
    ctx: &AtlasContext<'_>,
    jobs: &[AtlasCasterJob],
    objects: &[RenderObject],
    vg_system: Option<&VGSystem>,
) -> wgpu::CommandBuffer {
    use crate::shadow::atlas_allocator::TILE_PX;

    let mut encoder = ctx
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("shadow_atlas_encoder"),
        });
    if jobs.is_empty() {
        return encoder.finish();
    }

    let mut first = true;
    for job in jobs {
        let load_op = if first {
            first = false;
            wgpu::LoadOp::Clear(1.0)
        } else {
            wgpu::LoadOp::Load
        };
        let mut shadow_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("local_shadow_pass_point_cube"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: ctx.atlas_view,
                depth_ops: Some(wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        shadow_pass.set_bind_group(1, ctx.shadow_model_bind_group, &[]);

        for face_i in 0..6usize {
            let (col, row) =
                crate::shadow::atlas_allocator::tile_grid(job.tile_base + face_i as u32);
            let x = col * TILE_PX;
            let y = row * TILE_PX;
            // Reset per face: the indirect VG draw may have left another pipeline bound.
            shadow_pass.set_pipeline(&ctx.shadow_pass.pipeline);
            shadow_pass.set_bind_group(0, &ctx.face_matrix_bgs[job.face_base + face_i], &[]);
            shadow_pass.set_viewport(x as f32, y as f32, TILE_PX as f32, TILE_PX as f32, 0.0, 1.0);
            shadow_pass.set_scissor_rect(x, y, TILE_PX, TILE_PX);
            let mut on_graph = false;
            for run in batching::runs(
                objects.len(),
                |i| {
                    job.face_vis[face_i][i]
                        && !ctx.registry.skips_opaque_pass(objects[i].material_index)
                },
                |a, b| {
                    objects[a].mesh_index == objects[b].mesh_index
                        && batch_compatible(
                            ctx.graphs,
                            objects[a].material_index,
                            objects[b].material_index,
                        )
                        && masked_compatible(
                            ctx.alpha_test,
                            objects[a].material_index,
                            objects[b].material_index,
                        )
                },
            ) {
                let material = objects[run.start as usize].material_index;
                match ctx
                    .graphs
                    .and_then(|graphs| graphs.pass_binding(material, GraphPass::Shadow))
                {
                    Some((pipeline, params)) => {
                        shadow_pass.set_pipeline(pipeline);
                        shadow_pass.set_bind_group(GraphPass::Shadow.params_group(), params, &[]);
                        on_graph = true;
                    }
                    None if is_masked(ctx.alpha_test, material) => {
                        if let Some(bind_group) = ctx.registry.legacy_material_bind_group(material)
                        {
                            shadow_pass.set_pipeline(&ctx.masked.atlas);
                            shadow_pass.set_bind_group(2, bind_group, &[]);
                            on_graph = true;
                        }
                    }
                    None if on_graph => {
                        shadow_pass.set_pipeline(&ctx.shadow_pass.pipeline);
                        on_graph = false;
                    }
                    None => {}
                }
                if let Some(gpu_mesh) = ctx
                    .registry
                    .mesh_by_slot(objects[run.start as usize].mesh_index)
                {
                    shadow_pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
                    shadow_pass.set_index_buffer(
                        gpu_mesh.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    shadow_pass.draw_indexed(0..gpu_mesh.index_count, 0, run);
                }
            }
            if let Some(vg) = vg_system
                && vg.has_content()
            {
                vg.draw_shadow_indirect(
                    &mut shadow_pass,
                    ctx.vg_shadow_pass,
                    &ctx.face_matrix_bgs[job.face_base + face_i],
                    ctx.vg_shadow_instances_bg,
                );
            }
        }
    }
    encoder.finish()
}

pub struct VsmContext<'a> {
    pub device: &'a wgpu::Device,
    pub vsm_depth_pass: &'a crate::shadow::depth_pass::VsmDepthPass,
    pub vsm_pageinfo_bg: &'a wgpu::BindGroup,
    pub vsm_pages_views: &'a [wgpu::TextureView],
    pub registry: &'a GpuRegistry,
    /// Alpha-tested caster pipeline (MAT-06).
    pub masked: &'a crate::shadow::masked::MaskedShadow,
    /// Per material slot: masked caster.
    pub alpha_test: &'a [bool],
    /// Graph slots of the sun's shadow pages (MAT-07); `None` when no graph is bound.
    pub graphs: Option<&'a MaterialGraphs>,
}

/// Draws every object that can cast into each dirty page. `page_vps[i]` is the view-projection
/// of `dirty[i]`; objects whose bounds fall outside its xy range are skipped (casters may sit
/// anywhere along the light ray, so depth is not tested).
pub fn record_vsm_pages(
    ctx: &VsmContext<'_>,
    dirty: &[(u32, u32, u32, u16)],
    page_vps: &[Mat4],
    objects: &[RenderObject],
) -> wgpu::CommandBuffer {
    let mut encoder = ctx
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("vsm_pages_encoder"),
        });
    for (page_ord, &(_level, _px, _py, phys)) in dirty.iter().enumerate() {
        let mut page_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("vsm_page_depth"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                depth_slice: None,
                view: &ctx.vsm_pages_views[phys as usize],
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        page_pass.set_pipeline(&ctx.vsm_depth_pass.pipeline);
        page_pass.set_bind_group(0, ctx.vsm_pageinfo_bg, &[(page_ord as u32) * 256]);
        let page_vp = page_vps.get(page_ord).copied();
        let mut bound_masked = false;
        for run in batching::runs(
            objects.len(),
            |i| {
                !ctx.registry.skips_opaque_pass(objects[i].material_index)
                    && page_vp.is_none_or(|vp| aabb_overlaps_clip_xy(objects[i].bounds, vp))
            },
            |a, b| {
                objects[a].mesh_index == objects[b].mesh_index
                    && batch_compatible(
                        ctx.graphs,
                        objects[a].material_index,
                        objects[b].material_index,
                    )
                    && masked_compatible(
                        ctx.alpha_test,
                        objects[a].material_index,
                        objects[b].material_index,
                    )
            },
        ) {
            // Graph casters and masked casters use their own pipelines; the plain one is
            // rebound after them.
            let material = objects[run.start as usize].material_index;
            let masked = is_masked(ctx.alpha_test, material);
            if let Some((pipeline, params)) = ctx
                .graphs
                .and_then(|graphs| graphs.pass_binding(material, GraphPass::VsmDepth))
            {
                page_pass.set_pipeline(pipeline);
                page_pass.set_bind_group(0, ctx.vsm_pageinfo_bg, &[(page_ord as u32) * 256]);
                page_pass.set_bind_group(GraphPass::VsmDepth.params_group(), params, &[]);
                bound_masked = true;
            } else if masked {
                if let Some(bind_group) = ctx.registry.legacy_material_bind_group(material) {
                    page_pass.set_pipeline(&ctx.masked.vsm);
                    page_pass.set_bind_group(0, ctx.vsm_pageinfo_bg, &[(page_ord as u32) * 256]);
                    page_pass.set_bind_group(1, bind_group, &[]);
                    bound_masked = true;
                }
            } else if bound_masked {
                page_pass.set_pipeline(&ctx.vsm_depth_pass.pipeline);
                page_pass.set_bind_group(0, ctx.vsm_pageinfo_bg, &[(page_ord as u32) * 256]);
                bound_masked = false;
            }
            if let Some(gpu_mesh) = ctx
                .registry
                .mesh_by_slot(objects[run.start as usize].mesh_index)
            {
                page_pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
                page_pass
                    .set_index_buffer(gpu_mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                page_pass.draw_indexed(0..gpu_mesh.index_count, 0, run);
            }
        }
    }
    encoder.finish()
}

/// Two objects may share a draw run when both are plain, or both masked with one material.
fn masked_compatible(alpha_test: &[bool], a: usize, b: usize) -> bool {
    let (ma, mb) = (is_masked(alpha_test, a), is_masked(alpha_test, b));
    ma == mb && (!ma || a == b)
}

/// Whether the projected bounds touch the `[-1, 1]` xy square of `view_proj` (depth ignored).
fn aabb_overlaps_clip_xy(bounds: redox_math::Aabb, view_proj: Mat4) -> bool {
    let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    for x in [bounds.min.x, bounds.max.x] {
        for y in [bounds.min.y, bounds.max.y] {
            for z in [bounds.min.z, bounds.max.z] {
                let clip = view_proj * redox_math::Vec4::new(x, y, z, 1.0);
                if clip.w.abs() < 1.0e-8 {
                    return true;
                }
                let (nx, ny) = (clip.x / clip.w, clip.y / clip.w);
                min_x = min_x.min(nx);
                max_x = max_x.max(nx);
                min_y = min_y.min(ny);
                max_y = max_y.max(ny);
            }
        }
    }
    !(max_x < -1.0 || min_x > 1.0 || max_y < -1.0 || min_y > 1.0)
}

#[cfg(test)]
mod page_cull_tests {
    use super::*;
    use redox_math::{Aabb, Vec3};

    fn unit_ortho() -> Mat4 {
        // Maps world x/y in [-2, 2] to NDC [-1, 1]; z untouched.
        Mat4::from_scale(Vec3::new(0.5, 0.5, 1.0))
    }

    #[test]
    fn object_inside_the_page_is_kept() {
        let b = Aabb {
            min: Vec3::new(-1.0, -1.0, -9.0),
            max: Vec3::new(1.0, 1.0, 9.0),
        };
        assert!(aabb_overlaps_clip_xy(b, unit_ortho()));
    }

    #[test]
    fn object_outside_the_page_is_culled_even_when_deep_in_z() {
        let b = Aabb {
            min: Vec3::new(5.0, -1.0, -100.0),
            max: Vec3::new(6.0, 1.0, 100.0),
        };
        assert!(!aabb_overlaps_clip_xy(b, unit_ortho()));
    }

    #[test]
    fn object_straddling_the_edge_is_kept() {
        let b = Aabb {
            min: Vec3::new(1.5, -0.5, 0.0),
            max: Vec3::new(3.5, 0.5, 1.0),
        };
        assert!(aabb_overlaps_clip_xy(b, unit_ortho()));
    }
}
