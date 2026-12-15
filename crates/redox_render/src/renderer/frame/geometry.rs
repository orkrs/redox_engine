//! Main geometry passes: normal prepass + Hi-Z, forward, transparent and MSAA resolve (moved verbatim from frame.rs).

use super::super::*;
use super::FrameState;

impl Renderer {
    pub(super) fn pass_normal_prepass_hiz(&mut self, f: &mut FrameState<'_>) {
        f.touch("normals");
        f.touch("depth");
        // The Hi-Z pyramid is built from the depth buffer by `build_from_depth` below.
        f.touch("hiz");
        f.touch("material_surface");
        let objects = f.objects;
        let cam_eye = f.cam_eye;
        let encoder = &mut f.encoder;
        if self.mt_command_recording {
            let prepass_ctx = PrepassContext {
                device: &self.device,
                normal_pass: &self.normal_pass,
                normal_bind_group: &self.normal_bind_group,
                normal_view: &self.normal_view,
                surface_view: &self.material_surface_view,
                depth_view: &self.depth_view,
                registry: &self.registry,
                graphs: Some(&self.matgraphs),
            };
            let vis = self.main_vis_scratch.clone();
            let prepass_cmd = record_normal_prepass(&prepass_ctx, objects, &vis);
            f.mt_cmd_buffers.push(prepass_cmd);
        }
        // 2. Normal pass (normals + linear depth for SSAO)
        self.record_normal_pass(encoder, objects);
        if self.vsm_enabled && !self.probe_capture_active {
            let view_proj = Mat4::from_cols_array_2d(&self.camera_uniform.view_proj);
            self.vsm_page_request.record(
                &self.device,
                &self.queue,
                encoder,
                &self.depth_view,
                &self.vsm_info_buffer,
                view_proj,
                cam_eye,
                self.camera_uniform.proj[1][1],
                (self.internal_width, self.internal_height),
            );
        }

        // Build Hi-Z pyramid from this frame's depth, then late-cull meshlets
        // that Hi-Z of the *previous* frame rejected (1-frame disocclusion).
        self.hiz
            .build_from_depth(&self.device, &self.queue, encoder, &self.depth_view);
        if let Some(vg) = self.vg_system.as_mut()
            && vg.config.gpu_cull
            && vg.active_instance_count() > 0
        {
            let cam_pos = Vec3::new(
                self.camera_uniform.camera_pos[0],
                self.camera_uniform.camera_pos[1],
                self.camera_uniform.camera_pos[2],
            );
            vg.record_gpu_cull_phase2(
                &self.device,
                &self.queue,
                encoder,
                &self.camera_uniform.view_proj,
                cam_pos,
                &self.hiz,
            );
        }
        if let Some(vg) = self.vg_system.as_mut()
            && vg.dag_instance_count() > 0
        {
            let cam_pos = Vec3::new(
                self.camera_uniform.camera_pos[0],
                self.camera_uniform.camera_pos[1],
                self.camera_uniform.camera_pos[2],
            );
            vg.record_dag_phase2(
                &self.queue,
                &self.device,
                encoder,
                &self.camera_uniform.view_proj,
                cam_pos,
                &self.hiz,
            );
        }
    }

    pub(super) fn pass_forward(&mut self, f: &mut FrameState<'_>) {
        f.touch("hdr_color");
        f.touch("depth");
        f.touch("taa_velocity");
        f.touch("diffuse");
        f.touch("reactive");
        f.touch_scene_reads();
        // The MRT layout always attaches the reactive mask (spec F3-04): allocate once.
        if self.reactive_view.is_none() {
            self.ensure_reactive_texture();
        }
        let objects = f.objects;
        // Procedural sky: sky-view LUT (and IBL cube when the sun moved) before the pass.
        self.prepare_procedural_sky(&mut f.encoder, f.cam_eye);
        let encoder = &mut f.encoder;
        let hdr_resolve_pass = f.hdr_resolve_pass;
        let msaa_sample_count = self.msaa_sample_count;
        let debug_lines = std::mem::take(&mut self.current_debug_lines);
        if !debug_lines.is_empty() {
            self.debug_lines_pass
                .upload_lines(&self.queue, &debug_lines);
        }
        if self.forward_gpu_cull {
            let vp = Mat4::from_cols_array_2d(&self.camera_uniform.view_proj);
            self.forward_cull.record(
                encoder,
                &self.device,
                &self.queue,
                &vp,
                objects.len() as u32,
                true,
            );
        }
        // Skybox first in its own single-target pass (its pipeline has one output);
        // opaque geometry then renders as MRT (colour + motion vectors, spec F2-05).
        // Debug lines draw in the MRT pass (two-target pipeline since F2-05).
        {
            let sky_view = if msaa_sample_count > 1 {
                &self.hdr_msaa_view
            } else {
                &self.hdr_view
            };
            let mut sky_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("forward_pass_skybox"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: sky_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.05,
                            g: 0.05,
                            b: 0.08,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(
                    self.geometry_depth_attachment(wgpu::LoadOp::Clear(1.0)),
                ),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            // Skybox background:
            // opaque fragment overwrites it. Skipped while the dummy (black)
            // IBL placeholder is active.
            if let Some(sb) = &self.skybox_pass
                && (sb.sky.is_some() || !self.ibl_resource.is_dummy())
            {
                sb.draw(&mut sky_pass);
            }
        }
        if self.velocity_in_forward {
            // Camera-motion prelude: sky/background pixels keep fullscreen velocity,
            // geometry pixels are overwritten by the MRT pass below (spec F2-05).
            self.record_fullscreen_velocity(encoder, f.jittered_vp);
        }
        {
            let vel_load = if self.velocity_in_forward {
                wgpu::LoadOp::Load
            } else {
                wgpu::LoadOp::Clear(wgpu::Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                })
            };
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("forward_pass_hdr"),
                color_attachments: &[
                    Some(Self::hdr_color_attachment(
                        &self.hdr_view,
                        &self.hdr_msaa_view,
                        msaa_sample_count,
                        wgpu::LoadOp::Load,
                        hdr_resolve_pass,
                        HdrGeometryResolvePass::Forward,
                    )),
                    Some(self.velocity_color_attachment(
                        vel_load,
                        hdr_resolve_pass,
                        HdrGeometryResolvePass::Forward,
                    )),
                    Some(self.diffuse_color_attachment(
                        wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        hdr_resolve_pass,
                        HdrGeometryResolvePass::Forward,
                    )),
                    Some(self.reactive_color_attachment(
                        wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        hdr_resolve_pass,
                        HdrGeometryResolvePass::Forward,
                    )),
                ],
                depth_stencil_attachment: Some(self.geometry_depth_attachment(wgpu::LoadOp::Load)),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if self.forward_gpu_cull {
                self.record_draw_gpu(&mut render_pass);
            } else {
                self.record_draw(&mut render_pass, objects, &self.main_vis_scratch);
            }
            if !debug_lines.is_empty() {
                self.debug_lines_pass
                    .draw(&self.camera_bind_group, &mut render_pass);
            }
        }
    }

    /// Copies the opaque scene colour for refractive materials (MAT-06 step 4). Only when some
    /// material refracts. With MSAA the resolve normally happens at the end of the transparent
    /// pass, so the opaque colour is resolved here into the copy by an empty render pass.
    fn copy_scene_for_refraction(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if self.refractive_materials == 0 {
            return;
        }
        let size = self.hdr_texture.size();
        let stale = self.scene_copy.as_ref().is_none_or(|t| {
            t.size() != size
                || t.format() != self.hdr_texture.format()
                || t.mip_level_count() != crate::post::scene_copy::SCENE_COPY_MIP_COUNT
        });
        if stale {
            let texture = crate::post::scene_copy::create_scene_copy_texture(
                &self.device,
                size.width,
                size.height,
                self.hdr_texture.format(),
            );
            let (mips, chain_view) = crate::post::scene_copy::scene_copy_views(&texture);
            let down_bgs = crate::renderer::helpers::create_bloom_downsample_bgs(
                &self.bloom_pass,
                &self.device,
                &mips[0],
                &mips,
                &self.hdr_sampler,
            );
            self.scene_copy_view = chain_view;
            self.scene_copy_mip_views = Some(mips);
            self.scene_copy_down_bgs = Some(down_bgs);
            self.scene_copy = Some(texture);
            self.update_global_bind_group();
        }
        if let (Some(copy), Some(mips), Some(down_bgs)) = (
            &self.scene_copy,
            &self.scene_copy_mip_views,
            &self.scene_copy_down_bgs,
        ) {
            if self.msaa_sample_count > 1 {
                // Resolve-only pass: loads the multisampled opaque colour and resolves it into
                // mip 0; the multisampled content is stored for the transparent pass.
                let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("scene_copy_resolve"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        depth_slice: None,
                        view: &self.hdr_msaa_view,
                        resolve_target: Some(&mips[0]),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            } else {
                encoder.copy_texture_to_texture(
                    self.hdr_texture.as_image_copy(),
                    wgpu::TexelCopyTextureInfo {
                        texture: copy,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: size.width,
                        height: size.height,
                        depth_or_array_layers: 1,
                    },
                );
            }
            crate::post::scene_copy::record_scene_copy_mips(
                encoder,
                &self.bloom_pass,
                down_bgs,
                mips,
            );
            self.scene_copy_frames += 1;
        }
    }

    pub(super) fn pass_transparent(&mut self, f: &mut FrameState<'_>) {
        f.touch("hdr_color");
        f.touch("depth");
        f.touch("taa_velocity");
        f.touch("diffuse");
        f.touch("reactive");
        f.touch_scene_reads();
        let objects = f.objects;
        let encoder = &mut f.encoder;
        let hdr_resolve_pass = f.hdr_resolve_pass;
        let msaa_sample_count = self.msaa_sample_count;
        if self.has_alpha_objects(objects, &self.main_vis_scratch) {
            self.copy_scene_for_refraction(encoder);
            let mut transparent_render_pass =
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("transparent_pass"),
                    color_attachments: &[
                        Some(Self::hdr_color_attachment(
                            &self.hdr_view,
                            &self.hdr_msaa_view,
                            msaa_sample_count,
                            wgpu::LoadOp::Load,
                            hdr_resolve_pass,
                            HdrGeometryResolvePass::Transparent,
                        )),
                        Some(self.velocity_color_attachment(
                            if self.velocity_in_forward {
                                wgpu::LoadOp::Load
                            } else {
                                wgpu::LoadOp::Clear(wgpu::Color {
                                    r: 0.0,
                                    g: 0.0,
                                    b: 0.0,
                                    a: 1.0,
                                })
                            },
                            hdr_resolve_pass,
                            HdrGeometryResolvePass::Transparent,
                        )),
                        Some(self.diffuse_color_attachment(
                            wgpu::LoadOp::Load,
                            hdr_resolve_pass,
                            HdrGeometryResolvePass::Transparent,
                        )),
                        Some(self.reactive_color_attachment(
                            wgpu::LoadOp::Load,
                            hdr_resolve_pass,
                            HdrGeometryResolvePass::Transparent,
                        )),
                    ],
                    depth_stencil_attachment: Some(
                        self.geometry_depth_attachment(wgpu::LoadOp::Load),
                    ),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            // Taken into a local so the &mut-transparent call does not fight
            // the &self field borrow in the argument (F12-06 scratch pass).
            let visibility = std::mem::take(&mut self.main_vis_scratch);
            self.record_draw_transparent(&mut transparent_render_pass, objects, &visibility);
            self.record_draw_additive(&mut transparent_render_pass, objects, &visibility);
            drop(transparent_render_pass);
            self.main_vis_scratch = visibility;
        }
    }

    pub(super) fn pass_msaa_resolve_particles(&mut self, f: &mut FrameState<'_>) {
        // The resolve and the particle draw both use the HDR view and the depth view.
        f.touch("hdr_color");
        f.touch("depth");
        f.touch("reactive");
        let encoder = &mut f.encoder;
        if self.aa_sharp && self.msaa_sample_count > 1 {
            self.msaa_resolve_pass
                .record(encoder, &self.msaa_resolve_bg, &self.hdr_view);
            // SmartResolve owns the HDR resolve, so the transparent pass could not
            // resolve the reactive mask (spec F3-04): resolve it here with an empty
            // pass (same trick as the scene-copy resolve), before particles add theirs.
            if let Some(reactive) = &self.reactive_view {
                let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("reactive_msaa_resolve"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        depth_slice: None,
                        view: &self.reactive_msaa_view,
                        resolve_target: Some(reactive),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Discard,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            }
        }

        // ── 5d. GPU particles (billboards + reactive mask) ─────────────────
        // The reactive mask is cleared by the forward MRT attachment (spec F3-04);
        // glass marks from the transparent pass survive into particles/TAA.
        if let Some(ps) = &self.particle_system
            && (ps.last_alive_count > 0 || ps.gpu_sim_enabled)
        {
            let reactive = self.reactive_view.as_ref();
            let mut particle_pass =
                ps.begin_draw_pass(encoder, &self.hdr_view, &self.depth_view, reactive);
            ps.record_draw(&mut particle_pass, reactive);
        }
    }
}
